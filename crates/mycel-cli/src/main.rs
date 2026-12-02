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
    /// Crédits anonymes : jetons au porteur que la passerelle ne peut pas relier à toi.
    Credits {
        #[command(subcommand)]
        action: CreditsAction,
    },
}

#[derive(Subcommand)]
enum CreditsAction {
    /// Retire du solde du compte (MYCEL_TOKEN) en jetons anonymes, gardés dans MYCEL_CREDITS_FILE.
    Withdraw {
        /// Montant en dollars (au centime).
        amount_usd: f64,
    },
    /// Dépose tous les jetons gardés sur un compte neuf (par défaut) ou sur MYCEL_TOKEN. Pas
    /// besoin d'un compte existant pour un compte neuf.
    Redeem {
        /// Dépose sur le compte de MYCEL_TOKEN au lieu d'un compte neuf (moins anonyme).
        #[arg(long)]
        into_current: bool,
    },
    /// Affiche les jetons gardés.
    List,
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
        Command::Credits { action } => credits(action).await?,
    }
    Ok(())
}

/// Fichier des jetons : de l'argent au porteur, à garder comme un portefeuille.
fn credits_path() -> std::path::PathBuf {
    std::env::var("MYCEL_CREDITS_FILE")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "mycel-credits.json".into())
        .into()
}

/// Variable d'environnement renseignée (absente ou vide, c'est pareil).
fn env_set(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Retrait envoyé mais pas encore terminé : de quoi le finir après une coupure (le compte est
/// peut-être déjà débité). Contient les secrets d'aveuglement.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct PendingWithdrawal {
    request_id: String,
    blinded: Vec<mycel_core::credits::BlindRequest>,
    pending: Vec<mycel_core::credits::Pending>,
}

/// Contenu du fichier des jetons.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct CreditsFile {
    /// Empreinte des clés vue au premier retrait : si la passerelle change de clés, le CLI
    /// refuse (elle pourrait marquer les jetons).
    #[serde(default)]
    fingerprint: Option<String>,
    #[serde(default)]
    tokens: Vec<mycel_core::credits::Token>,
    /// Retrait en cours, enregistré avant l'envoi.
    #[serde(default)]
    withdrawal: Option<PendingWithdrawal>,
    /// Compte sur lequel un dépôt est en cours, enregistré avant le premier envoi : si le dépôt
    /// s'interrompt, ce qui a déjà été crédité reste joignable.
    #[serde(default)]
    redeem_into: Option<String>,
}

fn load_credits() -> Result<CreditsFile> {
    let path = credits_path();
    match std::fs::read_to_string(&path) {
        Ok(t) => serde_json::from_str(&t).context("fichier des jetons illisible"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(CreditsFile::default()),
        Err(e) => Err(e).with_context(|| format!("{}", path.display())),
    }
}

/// Écrit d'abord un fichier temporaire (lisible par toi seul) puis le renomme : une coupure ne
/// perd pas les jetons.
fn save_credits(f: &CreditsFile) -> Result<()> {
    use std::io::Write;
    let path = credits_path();
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(f)?;
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut out = opts
        .open(&tmp)
        .with_context(|| format!("{}", tmp.display()))?;
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    drop(out);
    std::fs::rename(&tmp, &path).with_context(|| format!("{}", path.display()))?;
    Ok(())
}

/// Vérifie que les clés de la passerelle sont celles attendues : l'empreinte publiée
/// (`MYCEL_CREDIT_KEYS_FINGERPRINT`) si elle est donnée, et celle vue au premier retrait.
fn check_fingerprint(seen: &str, file: &CreditsFile) -> Result<()> {
    match env_set("MYCEL_CREDIT_KEYS_FINGERPRINT") {
        Some(expected) if !expected.eq_ignore_ascii_case(seen) => bail!(
            "clés des crédits inattendues ({seen}) : la passerelle pourrait marquer tes jetons"
        ),
        Some(_) => {}
        None => eprintln!("Empreinte des clés : {seen} (compare-la à celle publiée par Mycel)"),
    }
    if let Some(known) = &file.fingerprint
        && known != seen
    {
        bail!("les clés des crédits ont changé depuis tes jetons ({known} → {seen}) : arrêt");
    }
    Ok(())
}

/// Position du jeton refusé dans le message de la passerelle « token 3 already spent ».
fn refused_token_index(body: &str, n: usize) -> Option<usize> {
    body.split("token ")
        .nth(1)?
        .split(' ')
        .next()?
        .parse::<usize>()
        .ok()
        .filter(|&i| i < n)
}

/// Erreur passagère (réseau, passerelle surchargée ou derrière un proxy) : on peut réessayer.
fn transient(e: &Error) -> bool {
    match e {
        Error::Http(_) => true,
        Error::Api { status, .. } => *status == 429 || *status >= 500,
        _ => false,
    }
}

fn gateway_url() -> String {
    env_set("MYCEL_GATEWAY_URL").unwrap_or_else(|| DEFAULT_GATEWAY.into())
}

/// Envoie (ou renvoie) le retrait enregistré et le termine. La même demande peut être renvoyée
/// sans risque : la passerelle ne débite qu'une fois et rend les mêmes signatures.
async fn finish_withdrawal(client: &Client, file: &mut CreditsFile) -> Result<()> {
    let Some(w) = file.withdrawal.clone() else {
        return Ok(());
    };
    let (keys, fp) = client.credit_keys().await?;
    check_fingerprint(&fp, file)?;
    let mut attempt = 0;
    let sigs = loop {
        match client.credits_issue(&w.request_id, &w.blinded).await {
            Ok(s) => break s,
            Err(e) if transient(&e) && attempt < 4 => {
                attempt += 1;
                eprintln!("Passerelle injoignable ({e}), nouvel essai…");
                tokio::time::sleep(std::time::Duration::from_secs(3 * attempt)).await;
            }
            // Refus définitif (solde insuffisant, demande invalide…) : la passerelle n'a rien
            // débité, le retrait est abandonné.
            Err(e) if matches!(e, Error::Api { .. }) && !transient(&e) => {
                file.withdrawal = None;
                save_credits(file)?;
                return Err(anyhow::Error::from(e).context("retrait refusé, rien n'a été débité"));
            }
            Err(e) => {
                return Err(anyhow::Error::from(e).context(
                    "retrait non terminé : il est gardé dans le fichier des jetons, \
                     relance la commande pour le finir",
                ));
            }
        }
    };
    let tokens = mycel_core::credits::finish(&keys, w.pending, &sigs)?;
    file.fingerprint = Some(fp);
    file.tokens.extend(tokens);
    file.withdrawal = None;
    save_credits(file)?;
    Ok(())
}

async fn credits(action: CreditsAction) -> Result<()> {
    let _ = dotenvy::dotenv();
    let mut file = load_credits()?;
    let total = |f: &CreditsFile| mycel_core::credits::total_cents(&f.tokens) as f64 / 100.0;
    match action {
        CreditsAction::List => {
            println!(
                "{} jeton(s), {:.2} $ ({})",
                file.tokens.len(),
                total(&file),
                credits_path().display()
            );
            if file.withdrawal.is_some() {
                println!("Un retrait est en cours : `mycel credits withdraw` le terminera.");
            }
            if let Some(b) = &file.redeem_into {
                println!("Un dépôt est en cours vers MYCEL_TOKEN={b}");
            }
        }
        CreditsAction::Withdraw { amount_usd } => {
            let client = client(false)?;
            // Un retrait interrompu passe d'abord : son compte est peut-être déjà débité.
            if file.withdrawal.is_some() {
                eprintln!("Fin du retrait interrompu…");
                finish_withdrawal(&client, &mut file).await?;
                println!(
                    "Retrait interrompu terminé. Total gardé : {:.2} $",
                    total(&file)
                );
            }
            if !amount_usd.is_finite() || amount_usd <= 0.0 {
                bail!("montant invalide");
            }
            let cents = (amount_usd * 100.0).round() as u64;
            let (keys, fp) = client.credit_keys().await?;
            check_fingerprint(&fp, &file)?;
            let (pending, blinded) = mycel_core::credits::prepare(&keys, cents)?;
            file.fingerprint = Some(fp);
            file.withdrawal = Some(PendingWithdrawal {
                request_id: mycel_core::chutes::attestation_nonce()?[..32].to_string(),
                blinded,
                pending,
            });
            // Enregistré avant l'envoi : rien n'est perdu si la réponse se perd.
            save_credits(&file)?;
            finish_withdrawal(&client, &mut file).await?;
            println!(
                "{:.2} $ retirés en jetons anonymes. Total gardé : {:.2} $ ({})",
                cents as f64 / 100.0,
                total(&file),
                credits_path().display()
            );
        }
        CreditsAction::Redeem { into_current } => {
            if file.tokens.is_empty() {
                bail!("aucun jeton dans {}", credits_path().display());
            }
            let bearer = match (&file.redeem_into, into_current) {
                // Dépôt interrompu : on continue vers le même compte.
                (Some(b), _) => b.clone(),
                (None, true) => env_set("MYCEL_TOKEN").context("MYCEL_TOKEN absent")?,
                (None, false) => mycel_core::chutes::attestation_nonce()?,
            };
            if file.redeem_into.is_none() && !into_current {
                file.redeem_into = Some(bearer.clone());
                save_credits(&file)?;
            }
            if !into_current || file.redeem_into.is_some() {
                println!("Compte qui reçoit les jetons (à garder secret) :");
                println!("MYCEL_TOKEN={bearer}");
            }
            // Client neuf, au nom du compte qui reçoit : nouvelle connexion, et aucune trace du
            // compte qui a payé dans ces requêtes.
            let client = Client::with_gateway(&gateway_url(), bearer.clone())?;
            let (_, fp) = client.credit_keys().await?;
            check_fingerprint(&fp, &file)?;
            let mut credited = 0.0;
            let mut balance = 0.0;
            let mut attempt = 0;
            while !file.tokens.is_empty() {
                let n = file
                    .tokens
                    .len()
                    .min(mycel_core::credits::MAX_TOKENS_PER_REQUEST);
                let batch: Vec<_> = file.tokens[..n].to_vec();
                match client.credits_redeem(&bearer, &batch).await {
                    Ok(v) => {
                        credited += v["credited_usd"].as_f64().unwrap_or(0.0);
                        balance = v["balance_usd"].as_f64().unwrap_or(0.0);
                        file.tokens.drain(..n);
                        save_credits(&file)?;
                        attempt = 0;
                    }
                    // Un jeton déjà dépensé (copie du fichier utilisée ailleurs) : on l'écarte.
                    Err(Error::Api {
                        status: 409, body, ..
                    }) => {
                        let i = refused_token_index(&body, n)
                            .with_context(|| format!("dépôt refusé : {body}"))?;
                        eprintln!("Jeton déjà dépensé, écarté.");
                        file.tokens.remove(i);
                        save_credits(&file)?;
                    }
                    Err(e) if transient(&e) && attempt < 4 => {
                        attempt += 1;
                        eprintln!("Passerelle injoignable ({e}), nouvel essai…");
                        tokio::time::sleep(std::time::Duration::from_secs(3 * attempt)).await;
                    }
                    Err(e) => {
                        return Err(anyhow::Error::from(e).context(
                            "dépôt interrompu : relance la commande, il continuera vers le \
                             même compte",
                        ));
                    }
                }
            }
            file.redeem_into = None;
            save_credits(&file)?;
            if credited <= 0.0 {
                bail!("aucun jeton valable : tous avaient déjà été dépensés");
            }
            println!("{credited:.2} $ déposés. Solde du compte : {balance:.2} $");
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
    fn refused_token_position_is_read() {
        assert_eq!(
            refused_token_index("{\"error\":{\"message\":\"token 3 already spent\"}}", 5),
            Some(3)
        );
        assert_eq!(refused_token_index("token 9 already spent", 5), None);
        assert_eq!(refused_token_index("autre erreur", 5), None);
    }

    #[test]
    fn nonce_is_64_hex_chars() {
        let n = mycel_core::chutes::attestation_nonce().unwrap();
        assert_eq!(n.len(), 64);
        assert!(n.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
