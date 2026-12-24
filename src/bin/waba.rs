//! `waba`: the WhatsApp Cloud API from your terminal (feature `cli`).
//!
//! Credentials come from the environment (or a `.env`-style export): `WABA_ACCESS_TOKEN`,
//! `WABA_PHONE_NUMBER_ID`, `WABA_BUSINESS_ACCOUNT_ID`, `WABA_APP_SECRET`. They are never printed.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use waba::campaign::{Campaign, Recipient};
use waba::outbox::{Limits, Outbox};
use waba::templates::NewTemplate;
use waba::{Client, Message};

#[derive(Parser)]
#[command(name = "waba", version, about = "WhatsApp Business Cloud API from the terminal (unofficial)")]
struct Cli {
    /// Access token (prefer the environment variable).
    #[arg(long, env = "WABA_ACCESS_TOKEN", hide_env_values = true, global = true)]
    token: Option<String>,
    /// Phone number id to send from.
    #[arg(long, env = "WABA_PHONE_NUMBER_ID", global = true)]
    phone_number_id: Option<String>,
    /// Business account id (templates, numbers, flows, analytics).
    #[arg(long, env = "WABA_BUSINESS_ACCOUNT_ID", global = true)]
    business_account_id: Option<String>,
    /// Graph API base URL (point it at a mock server for tests).
    #[arg(long, env = "WABA_BASE_URL", global = true)]
    base_url: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Send a text or a template.
    Send {
        /// Recipient number, such as +923001234567.
        #[arg(long)]
        to: String,
        /// Text to send (inside the 24-hour window).
        #[arg(long, conflicts_with = "template")]
        text: Option<String>,
        /// Template name.
        #[arg(long)]
        template: Option<String>,
        /// Template language.
        #[arg(long, default_value = "en_US")]
        lang: String,
        /// Positional body variables, in order.
        #[arg(long = "var")]
        vars: Vec<String>,
    },
    /// Templates.
    #[command(subcommand)]
    Templates(Templates),
    /// Media.
    #[command(subcommand)]
    Media(Media),
    /// List the business account's phone numbers.
    Numbers,
    /// Show the business profile.
    Profile,
    /// Create a QR code that opens a chat with a prefilled message.
    Qr {
        /// The prefilled message.
        message: String,
    },
    /// Send a template to everyone in a CSV (column `to` or `phone`; other columns are variables).
    Campaign {
        /// Campaign name (its checkpoint key; re-run with the same name to resume).
        #[arg(long)]
        name: String,
        /// The CSV file.
        #[arg(long)]
        csv: PathBuf,
        /// Template name.
        #[arg(long)]
        template: String,
        /// Template language.
        #[arg(long, default_value = "en_US")]
        lang: String,
        /// Use named body variables (column names) instead of positional ones (column order).
        #[arg(long)]
        named: bool,
        /// Check and report without sending.
        #[arg(long)]
        dry_run: bool,
        /// SQLite file for opt-outs and checkpoints.
        #[arg(long, default_value = "waba-state.sqlite")]
        state: PathBuf,
        /// Write the report as CSV here.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Webhook helpers for local development.
    #[command(subcommand)]
    Webhook(Webhook),
    /// Flows helpers.
    #[command(subcommand)]
    Flows(Flows),
}

#[derive(Subcommand)]
enum Templates {
    /// List templates.
    List,
    /// Check a template JSON file against Meta's review rules.
    Lint {
        /// `{"name","language","category","components"}`
        file: PathBuf,
    },
    /// Lint, then submit a template JSON file.
    Create {
        /// The file.
        file: PathBuf,
    },
}

#[derive(Subcommand)]
enum Media {
    /// Upload a file; prints the media id.
    Upload {
        /// The file.
        file: PathBuf,
        /// Its MIME type.
        #[arg(long)]
        mime: String,
    },
    /// Download a media id to a file.
    Download {
        /// The media id.
        id: String,
        /// Where to write it.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum Webhook {
    /// Print the X-Hub-Signature-256 header for a body.
    Sign {
        /// The JSON body.
        file: PathBuf,
        /// App secret.
        #[arg(long, env = "WABA_APP_SECRET", hide_env_values = true)]
        secret: String,
    },
    /// POST a signed body to your local endpoint, as Meta would.
    Send {
        /// Your endpoint, such as http://127.0.0.1:8000/whatsapp/webhook.
        url: String,
        /// The JSON body.
        file: PathBuf,
        /// App secret.
        #[arg(long, env = "WABA_APP_SECRET", hide_env_values = true)]
        secret: String,
    },
    /// Parse a body and print the events it holds.
    Parse {
        /// The JSON body.
        file: PathBuf,
    },
}

#[derive(Subcommand)]
enum Flows {
    /// Make an RSA-2048 key pair for a flow endpoint.
    Keygen {
        /// Folder to write flows-private.pem and flows-public.pem into.
        #[arg(long, default_value = ".")]
        out_dir: PathBuf,
    },
    /// Upload the public key for the phone number.
    UploadKey {
        /// The public PEM.
        file: PathBuf,
    },
    /// Decrypt a captured endpoint request with your private key.
    Decrypt {
        /// The request body.
        file: PathBuf,
        /// The private PEM.
        #[arg(long)]
        key: PathBuf,
    },
}

fn client(cli: &Cli) -> waba::Result<Client> {
    let token = cli.token.clone().ok_or(waba::Error::NotConfigured("WABA_ACCESS_TOKEN"))?;
    let id = cli.phone_number_id.clone().ok_or(waba::Error::NotConfigured("WABA_PHONE_NUMBER_ID"))?;
    let mut builder = Client::builder(token, id);
    if let Some(waba_id) = &cli.business_account_id {
        builder = builder.business_account_id(waba_id);
    }
    if let Some(base) = &cli.base_url {
        builder = builder.base_url(base);
    }
    builder.build()
}

fn read(path: &PathBuf) -> waba::Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| waba::Error::Invalid(format!("{}: {e}", path.display())))
}

fn print(value: &impl serde::Serialize) {
    println!("{}", serde_json::to_string_pretty(value).unwrap_or_default());
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            if let Some(api) = error.api() {
                if api.is_recipient_not_allowed() {
                    eprintln!("hint: add this number to the test number's allowed list in API Setup.");
                } else if api.is_outside_window() {
                    eprintln!("hint: the 24-hour window is closed; send a template (--template).");
                }
            }
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> waba::Result<ExitCode> {
    match &cli.command {
        Command::Send { to, text, template, lang, vars } => {
            let message = match (text, template) {
                (Some(text), _) => Message::text(text),
                (None, Some(name)) => {
                    let message = Message::template(name, lang);
                    if vars.is_empty() { message } else { message.body_text(vars.clone()) }
                }
                (None, None) => Message::template("hello_world", "en_US"),
            };
            let sent = client(&cli)?.send(to, message).await?;
            println!("{}", sent.message_id);
        }
        Command::Templates(Templates::List) => {
            for t in client(&cli)?.templates().list().await? {
                println!("{}\t{}\t{}\t{}", t.name, t.language, t.status, t.category);
            }
        }
        Command::Templates(Templates::Lint { file } | Templates::Create { file }) => {
            let template: NewTemplate = serde_json::from_slice(&read(file)?)
                .map_err(|e| waba::Error::Invalid(format!("template JSON: {e}")))?;
            let lints = template.lint();
            for lint in &lints {
                println!("{} {}", if lint.error { "error:" } else { "warning:" }, lint.message);
            }
            if lints.iter().any(|l| l.error) {
                return Ok(ExitCode::FAILURE);
            }
            if matches!(cli.command, Command::Templates(Templates::Create { .. })) {
                let created = client(&cli)?.templates().create(&template).await?;
                println!("{} {}", created.id, created.status);
            } else if lints.is_empty() {
                println!("ok");
            }
        }
        Command::Media(Media::Upload { file, mime }) => {
            let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_owned();
            println!("{}", client(&cli)?.media().upload(read(file)?, mime, &name).await?);
        }
        Command::Media(Media::Download { id, out }) => {
            let (_, bytes) = client(&cli)?.media().download(id).await?;
            std::fs::write(out, &bytes).map_err(|e| waba::Error::Invalid(e.to_string()))?;
            println!("{} bytes", bytes.len());
        }
        Command::Numbers => print(&client(&cli)?.business().phone_numbers().await?),
        Command::Profile => print(&client(&cli)?.business().profile().await?),
        Command::Qr { message } => print(&client(&cli)?.business().create_qr(message, true).await?),
        Command::Campaign { name, csv, template, lang, named, dry_run, state, report } => {
            let text = String::from_utf8(read(csv)?).map_err(|_| waba::Error::Invalid("CSV is not UTF-8".into()))?;
            let recipients = Recipient::from_csv(&text)?;
            let url = format!("sqlite://{}?mode=rwc", state.display());
            let pool = sqlx::SqlitePool::connect(&url)
                .await
                .map_err(|_| waba::Error::Store("cannot open the state file".into()))?;
            let store = Arc::new(waba::store::SqlStore::new(pool));
            store.migrate().await?;
            let (template, lang, named) = (template.clone(), lang.clone(), *named);
            let outbox = Outbox::new(client(&cli)?, Limits::default());
            let result = Campaign::new(name.clone(), store)
                .recipients(recipients)
                .message(move |r| {
                    let message = Message::template(&template, &lang);
                    if r.vars.is_empty() {
                        message
                    } else if named {
                        message.body_named(r.vars.iter().map(|(k, v)| (k.clone(), v.clone())))
                    } else {
                        message.body_text(r.vars.values().cloned())
                    }
                })
                .dry_run(*dry_run)
                .run(&outbox)
                .await?;
            println!(
                "sent {}, would send {}, opted out {}, already sent {}, capped {}, failed {}",
                result.sent,
                result.would_send,
                result.skipped_opted_out,
                result.skipped_already_sent,
                result.frequency_capped,
                result.failed.len()
            );
            if let Some(path) = report {
                std::fs::write(path, result.to_csv()).map_err(|e| waba::Error::Invalid(e.to_string()))?;
            }
        }
        Command::Webhook(Webhook::Sign { file, secret }) => println!("{}", waba::webhook::sign(&read(file)?, secret)),
        Command::Webhook(Webhook::Send { url, file, secret }) => {
            let body = read(file)?;
            let signature = waba::webhook::sign(&body, secret);
            let response = reqwest::Client::new()
                .post(url)
                .header("content-type", "application/json")
                .header(waba::webhook::SIGNATURE_HEADER, signature)
                .body(body)
                .send()
                .await
                .map_err(|_| waba::Error::Transport("could not reach the endpoint".into()))?;
            println!("{}", response.status());
        }
        Command::Webhook(Webhook::Parse { file }) => {
            let events = waba::webhook::parse(&read(file)?).map_err(|e| waba::Error::Invalid(e.to_string()))?;
            for event in events {
                println!("{event:?}");
            }
        }
        Command::Flows(Flows::Keygen { out_dir }) => {
            let (private, public) = waba::flows::generate_keypair()?;
            let write = |name: &str, text: &str| {
                std::fs::write(out_dir.join(name), text).map_err(|e| waba::Error::Invalid(e.to_string()))
            };
            write("flows-private.pem", &private)?;
            write("flows-public.pem", &public)?;
            println!("wrote flows-private.pem (keep it secret) and flows-public.pem");
        }
        Command::Flows(Flows::UploadKey { file }) => {
            let pem = String::from_utf8(read(file)?).map_err(|_| waba::Error::Invalid("not a PEM".into()))?;
            client(&cli)?.flows().set_public_key(&pem).await?;
            println!("uploaded");
        }
        Command::Flows(Flows::Decrypt { file, key }) => {
            let pem = String::from_utf8(read(key)?).map_err(|_| waba::Error::Invalid("not a PEM".into()))?;
            let (value, _, _) = waba::flows::FlowEndpoint::from_pem(&pem)?.decrypt(&read(file)?)?;
            print(&value);
        }
    }
    Ok(ExitCode::SUCCESS)
}
