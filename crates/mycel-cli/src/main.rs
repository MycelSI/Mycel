use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use mycel_core::chutes::{AttestationReport, Client, Freshness};

/// Outil en ligne de commande de Mycel.
#[derive(Parser)]
#[command(name = "mycel", version, about)]
struct Cli {
    /// Appelle Chutes directement avec CHUTES_API_KEY, sans passer par la passerelle.
    #[arg(long, global = true)]
    direct: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Affiche la version du cœur Mycel.
    Version,
    /// Liste les modèles Chutes qui tournent dans une enclave (TEE).
    Models {
        /// Affiche aussi les modèles hors enclave.
        #[arg(long)]
        all: bool,
    },
    /// Vérifie l'attestation TEE de toutes les instances d'un modèle.
    Attest {
        /// Nom du modèle, par exemple `Qwen/Qwen3.6-27B-TEE`.
        model: String,
    },
    /// Envoie un message chiffré de bout en bout à une instance attestée.
    Chat {
        /// Nom du modèle, par exemple `Qwen/Qwen3.6-27B-TEE`.
        model: String,
        /// Le message à envoyer.
        message: String,
        /// Nombre maximal de jetons de réponse.
        #[arg(long, default_value_t = 4096)]
        max_tokens: u32,
        /// Affiche la réponse déchiffrée complète (JSON). Implique --no-stream.
        #[arg(long)]
        raw: bool,
        /// Attend la réponse complète au lieu de l'afficher au fur et à mesure.
        #[arg(long)]
        no_stream: bool,
    },
}

/// Adresse de la passerelle si `MYCEL_GATEWAY_URL` n'est pas défini.
const DEFAULT_GATEWAY: &str = "http://127.0.0.1:8080";

/// Par défaut, tout passe par la passerelle Mycel : la clé Chutes n'est pas nécessaire ici.
fn client(direct: bool) -> Result<Client> {
    let _ = dotenvy::dotenv();
    if direct {
        let key = std::env::var("CHUTES_API_KEY")
            .context("CHUTES_API_KEY absente : ajoute-la dans le fichier .env")?;
        eprintln!("Connexion directe à Chutes");
        return Ok(Client::new(key)?);
    }
    let url = std::env::var("MYCEL_GATEWAY_URL").unwrap_or_else(|_| DEFAULT_GATEWAY.into());
    let token = std::env::var("MYCEL_TOKEN")
        .context("MYCEL_TOKEN absent : ajoute le jeton de test de la passerelle dans .env")?;
    eprintln!("Via la passerelle {url}");
    Ok(Client::with_gateway(&url, token)?)
}

fn print_freshness(f: Option<&Freshness>) {
    match f {
        Some(f) => println!(
            "    Fraîcheur             : beacon drand n°{} vérifié, il y a {} s (preuve partagée)",
            f.round, f.age_secs
        ),
        None => println!("    Fraîcheur             : nonce aléatoire de ce client"),
    }
}

fn print_report(r: &AttestationReport) {
    println!(
        "    TDX (DCAP)            : signature Intel valide, TCB {}",
        r.tcb_status
    );
    println!("    Mode debug            : désactivé");
    println!("    Nonce + clé E2EE      : liés dans report_data");
    println!("    Certificat TLS        : lié dans report_data");
    println!(
        "    Possession de la clé  : {}",
        if r.key_possession_verified {
            "signature RSA vérifiée"
        } else {
            "non vérifiable (proxy d'attestation < 0.2.0)"
        }
    );
    for g in &r.gpus {
        println!(
            "    {:<22}: attesté par NVIDIA ({}, pilote {}, VBIOS {})",
            g.name, g.hwmodel, g.driver_version, g.vbios_version
        );
    }
    if let Some(reference) = &r.reference {
        println!("    Logiciel              : image officielle Chutes, {reference}");
    }
    println!("    MRTD                  : {}", r.mr_td);
    for (i, rtmr) in r.rtmrs.iter().enumerate() {
        println!("    RTMR{i}                 : {rtmr}");
    }
}

async fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Version => println!("mycel-core {}", mycel_core::version()),

        Command::Models { all } => {
            let client = client(cli.direct)?;
            let mut models = client.models().await?;
            if !all {
                models.retain(|m| m.confidential_compute);
            }
            models.sort_by(|a, b| a.id.cmp(&b.id));
            for m in &models {
                let tee = if m.confidential_compute { "TEE" } else { "   " };
                let ctx = m
                    .context_length
                    .map(|c| format!("{}k", c / 1000))
                    .unwrap_or_default();
                println!("{tee}  {:<45} {:>6}  {}", m.id, ctx, m.chute_id);
            }
            println!("\n{} modèle(s)", models.len());
        }

        Command::Attest { model } => {
            let client = client(cli.direct)?;
            let model = client.resolve_confidential(&model).await?;
            println!("Attestation de {} (chute {})", model.id, model.chute_id);
            let att = client.attest(&model).await?;
            let results = att.results;
            print_freshness(att.freshness.as_ref());
            if results.is_empty() {
                bail!("aucune instance E2EE active pour ce modèle");
            }
            let mut ok = 0;
            for (id, outcome) in &results {
                match outcome {
                    Ok(r) => {
                        ok += 1;
                        println!("\n  [OK]    instance {id}");
                        print_report(r);
                    }
                    Err(e) => println!("\n  [ÉCHEC] instance {id}\n    {e}"),
                }
            }
            println!("\n{ok}/{} instance(s) attestée(s)", results.len());
            if ok == 0 {
                bail!("aucune instance n'a passé l'attestation");
            }
        }

        Command::Chat {
            model,
            message,
            max_tokens,
            raw,
            no_stream,
        } => {
            let client = client(cli.direct)?;
            let messages = serde_json::json!([{"role": "user", "content": message}]);
            if !no_stream && !raw {
                use std::io::Write;
                println!("Réponse déchiffrée (en direct) :\n");
                let reply = client
                    .secure_chat_stream(&model, messages, max_tokens, |t| {
                        print!("{t}");
                        let _ = std::io::stdout().flush();
                    })
                    .await?;
                println!(
                    "\n\nModèle : {}\nInstances attestées : {}/{}\nInstance utilisée : {}",
                    reply.model.id,
                    reply.instances_verified,
                    reply.instances_total,
                    reply.attestation.instance_id
                );
                print_freshness(reply.freshness.as_ref());
                print_report(&reply.attestation);
                match &reply.usage {
                    Some(u) => println!(
                        "    Usage                 : {} jetons d'entrée, {} jetons de sortie",
                        u["prompt_tokens"], u["completion_tokens"]
                    ),
                    None => println!("    Usage                 : non reçu"),
                }
                return Ok(());
            }
            let reply = client.secure_chat(&model, messages, max_tokens).await?;
            println!(
                "Modèle : {}\nInstances attestées : {}/{}\nInstance utilisée : {}",
                reply.model.id,
                reply.instances_verified,
                reply.instances_total,
                reply.attestation.instance_id
            );
            print_freshness(reply.freshness.as_ref());
            print_report(&reply.attestation);
            println!("\nRéponse déchiffrée :\n");
            if raw {
                println!("{}", serde_json::to_string_pretty(&reply.response)?);
            } else {
                let msg = &reply.response["choices"][0]["message"];
                match msg["content"].as_str() {
                    Some(text) => println!("{}", text.trim()),
                    None => println!("{}", serde_json::to_string_pretty(&reply.response)?),
                }
            }
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    run(Cli::parse()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn nonce_is_64_hex_chars() {
        let n = mycel_core::chutes::attestation_nonce().unwrap();
        assert_eq!(n.len(), 64);
        assert!(n.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
