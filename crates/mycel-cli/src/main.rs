use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use mycel_core::chutes::{AttestationReport, BalanceNotice, Client, Error, Freshness};
use mycel_core::wallet::{self, AutoTopUp, Method, Wallet};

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
    /// Affiche le solde du compte Mycel.
    Balance,
    /// Recharge le compte depuis le portefeuille (MYCEL_WALLET_KEY).
    Topup {
        /// `ethereum:usdc` ou `robinhood:usdg` (payé depuis MYCEL_WALLET_KEY), ou `zcash:zec` ou
        /// `monero:xmr` (à payer depuis ton propre portefeuille).
        method: String,
        /// Crédit voulu, en dollars (les frais de conversion et de réseau s'ajoutent).
        amount_usd: f64,
        /// ZEC ou XMR : ton adresse de remboursement si l'échange échoue (requise pour ZEC).
        #[arg(long)]
        refund: Option<String>,
    },
}

/// Seuil de recharge automatique par défaut, en dollars.
const DEFAULT_AUTO_TOPUP_BELOW: f64 = 1.0;

fn rpc_url(method: Method) -> String {
    std::env::var(method.rpc_env()).unwrap_or_else(|_| method.default_rpc().into())
}

fn wallet_from_env() -> Result<Wallet> {
    let key = std::env::var("MYCEL_WALLET_KEY")
        .context("MYCEL_WALLET_KEY absent : clé privée du portefeuille qui paie")?;
    Ok(Wallet::from_hex(&key)?)
}

/// Recharge automatique, si `MYCEL_AUTO_TOPUP` est défini (`ethereum:usdc:10`, par exemple).
fn auto_top_up_from_env() -> Result<Option<AutoTopUp>> {
    let Ok(spec) = std::env::var("MYCEL_AUTO_TOPUP") else {
        return Ok(None);
    };
    let below = match std::env::var("MYCEL_AUTO_TOPUP_BELOW") {
        Ok(b) => b
            .parse()
            .context("MYCEL_AUTO_TOPUP_BELOW : montant en dollars attendu")?,
        Err(_) => DEFAULT_AUTO_TOPUP_BELOW,
    };
    let auto = AutoTopUp::parse(&spec, below).with_context(|| {
        format!(
            "MYCEL_AUTO_TOPUP invalide : « moyen:montant », par exemple ethereum:usdc:10 \
             (moyens : ethereum:usdc, robinhood:usdg ; {} $ au plus)",
            wallet::MAX_TOPUP_USD
        )
    })?;
    Ok(Some(auto))
}

async fn do_top_up(client: &Client, method: Method, usd: f64) -> Result<f64> {
    let w = wallet_from_env()?;
    eprintln!(
        "Recharge de {usd} $ en {} depuis {} : devis…",
        method.label(),
        w.address()
    );
    let balance = wallet::top_up(client, &w, method, usd, &rpc_url(method), |p| match p {
        wallet::Progress::Quoted(q) => eprintln!(
            "Devis : envoi de {} pour {:.2} $ de crédit (frais {:.2} $), adresse à usage unique {}",
            q.send_amount, q.credit_usd, q.total_fee_usd, q.address
        ),
        wallet::Progress::Paid(tx) => {
            eprintln!("Payé ({tx}). Attente des confirmations et du crédit…")
        }
    })
    .await?;
    eprintln!("Recharge créditée. Nouveau solde : {balance:.4} $");
    Ok(balance)
}

/// Recharge en ZEC ou en XMR : affiche quoi envoyer et où, puis attend le crédit. Le paiement se
/// fait depuis ton propre portefeuille ; un service d'échange le convertit en USDC pour Mycel.
async fn swap_top_up(client: &Client, method: &str, usd: f64, refund: Option<&str>) -> Result<()> {
    let q = client.deposit_quote(method, usd, refund).await?;
    let p = &q["pay_with"];
    let invoice = q["invoice"].as_str().context("devis sans identifiant")?;
    println!(
        "Envoie exactement {} {} à :

    {}
",
        p["amount"].as_str().unwrap_or("?"),
        p["asset"].as_str().unwrap_or(method),
        p["deposit_address"].as_str().unwrap_or("?")
    );
    if let Some(memo) = p["deposit_memo"].as_str() {
        println!(
            "Avec le mémo / l'identifiant : {memo}
"
        );
    }
    println!(
        "Crédit : {:.2} $ ; frais Mycel : {:.2} $ ; frais d'échange ({}) : {}",
        q["credit_usd"].as_f64().unwrap_or(0.0),
        q["total_fee_usd"].as_f64().unwrap_or(0.0),
        p["provider"].as_str().unwrap_or("?"),
        p["swap_fee_usd"]
            .as_f64()
            .map_or("inconnus".to_string(), |f| format!("{f:.2} $")),
    );
    let deadline = p["pay_before"].as_u64().unwrap_or(0);
    println!(
        "À payer dans les {} min. Attente du crédit (Ctrl+C pour arrêter, le crédit se fera quand même)…",
        deadline.saturating_sub(now_secs()) / 60
    );
    loop {
        let s = client.deposit_quote_status(invoice).await?;
        if s["status"].as_str() == Some("credited") {
            println!(
                "Recharge créditée. Nouveau solde : {:.4} $",
                s["balance_usd"].as_f64().unwrap_or(0.0)
            );
            return Ok(());
        }
        if now_secs() > deadline + 2 * 3600 {
            bail!("toujours pas crédité, 2 h après la limite : vérifie l'échange chez le service");
        }
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Alerte de solde bas, puis recharge automatique si elle est configurée.
async fn after_reply(client: &Client, notice: Option<BalanceNotice>) -> Result<()> {
    let Some(n) = notice else {
        return Ok(());
    };
    println!("    Solde restant         : {:.4} $", n.balance_usd);
    let auto = auto_top_up_from_env()?;
    match auto {
        Some(a) if a.should_top_up(n.balance_usd) => {
            do_top_up(client, a.method, a.amount_usd).await?;
        }
        Some(_) => {}
        None if n.low => eprintln!(
            "\nAttention : ton solde est bas ({:.4} $). Recharge avec `mycel topup ethereum:usdc 10`, \
             ou active la recharge automatique (MYCEL_AUTO_TOPUP=ethereum:usdc:10).",
            n.balance_usd
        ),
        None => {}
    }
    Ok(())
}

fn is_payment_required(e: &Error) -> bool {
    matches!(e, Error::Api { status: 402, .. })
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
                let send = || {
                    client.secure_chat_stream(&model, messages.clone(), max_tokens, |t| {
                        print!("{t}");
                        let _ = std::io::stdout().flush();
                    })
                };
                let reply = match send().await {
                    // Sans solde : recharge automatique si elle est configurée, puis un essai de plus.
                    Err(e) if is_payment_required(&e) => match auto_top_up_from_env()? {
                        Some(a) => {
                            eprintln!("Solde insuffisant.");
                            do_top_up(&client, a.method, a.amount_usd).await?;
                            send().await?
                        }
                        None => bail!(
                            "solde insuffisant. Recharge avec `mycel topup ethereum:usdc 10`, ou active \
                             la recharge automatique (MYCEL_AUTO_TOPUP=ethereum:usdc:10)."
                        ),
                    },
                    other => other?,
                };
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
                after_reply(&client, reply.balance).await?;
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
        Command::Balance => {
            let client = client(false)?;
            let b = client.balance().await?;
            println!("Solde : {:.4} $", b.balance_usd);
            if b.low {
                println!("Solde bas : pense à recharger (mycel topup ethereum:usdc 10).");
            }
            match auto_top_up_from_env()? {
                Some(a) => println!(
                    "Recharge automatique : {} $ en {} sous {} $",
                    a.amount_usd,
                    a.method.label(),
                    a.below_usd
                ),
                None => println!("Recharge automatique : désactivée (MYCEL_AUTO_TOPUP)"),
            }
        }

        Command::Topup {
            method,
            amount_usd,
            refund,
        } => {
            let client = client(false)?;
            match method.as_str() {
                "zcash:zec" | "monero:xmr" => {
                    swap_top_up(&client, &method, amount_usd, refund.as_deref()).await?
                }
                _ => {
                    let m = Method::parse(&method).context(
                        "moyen inconnu : ethereum:usdc, robinhood:usdg, zcash:zec ou monero:xmr",
                    )?;
                    do_top_up(&client, m, amount_usd).await?;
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
