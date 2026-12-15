use std::time::Duration;

use serenity::all::{Colour, CreateEmbed, CreateEmbedFooter, MessageId, Timestamp};

use crate::state::{Coming, Run};

const SUCCESS: Colour = Colour(0x0057_F287);
const ERROR: Colour = Colour(0x00ED_4245);
const WARNING: Colour = Colour(0x00FE_E75C);
const INFO: Colour = Colour(0x0058_65F2);

const FIELD_LIMIT: usize = 1024;
const DESCRIPTION_LIMIT: usize = 4096;
const MEMBERS_PER_PAGE: usize = 40;

pub const TIMEOUT_REASON: &str = "Spam del comando fen";
pub const BUTTON_LABEL: &str = "Mostra fagatrons";
pub const COMING_LABEL: &str = "Sto arrivando";
pub const COMING_LIST_LABEL: &str = "In arrivo";
pub const COMING_MODAL_TITLE: &str = "Sto arrivando";
pub const COMING_INPUT_ID: &str = "when";
pub const COMING_INPUT_LABEL: &str = "Quando arrivi? (opzionale)";
pub const COMING_INPUT_PLACEHOLDER: &str = "es. 18:30, tra 10 minuti, adesso";

pub const COMING_BUTTON_PREFIX: &str = "coming";
pub const COMING_MODAL_PREFIX: &str = "coming_modal";
pub const COMING_LIST_PREFIX: &str = "coming_list";
pub const MEMBERS_PAGE_PREFIX: &str = "members_page";

pub fn coming_button_id(run_id: MessageId) -> String {
    format!("{COMING_BUTTON_PREFIX}:{run_id}")
}

pub fn coming_modal_id(run_id: MessageId) -> String {
    format!("{COMING_MODAL_PREFIX}:{run_id}")
}

pub fn coming_list_id(run_id: MessageId) -> String {
    format!("{COMING_LIST_PREFIX}:{run_id}")
}

pub fn members_page_id(run_id: MessageId, page: usize) -> String {
    format!("{MEMBERS_PAGE_PREFIX}:{run_id}:{page}")
}

fn parse_message_id(value: &str) -> Option<MessageId> {
    // `MessageId::new` panics on zero, and custom ids are cheap to forge.
    match value.parse::<u64>() {
        Ok(id) if id != 0 => Some(MessageId::new(id)),
        _ => None,
    }
}

/// Parses `<prefix>:<message id>` custom ids.
pub fn parse_id(custom_id: &str, prefix: &str) -> Option<MessageId> {
    parse_message_id(custom_id.strip_prefix(prefix)?.strip_prefix(':')?)
}

/// Parses `<prefix>:<message id>:<page>` custom ids.
pub fn parse_id_with_page(custom_id: &str, prefix: &str) -> Option<(MessageId, usize)> {
    let value = custom_id.strip_prefix(prefix)?.strip_prefix(':')?;
    let (id, page) = value.split_once(':')?;
    Some((parse_message_id(id)?, page.parse().ok()?))
}

fn embed(title: &str, colour: Colour) -> CreateEmbed {
    CreateEmbed::new()
        .title(title)
        .color(colour)
        .footer(CreateEmbedFooter::new("FenBot • fen responsibly"))
        .timestamp(Timestamp::now())
}

fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }

    let mut truncated: String = value.chars().take(max.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

pub fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{:.1}s", duration.as_secs_f64())
    }
}

pub fn dm_content(username: &str, custom_message: &str) -> String {
    format!("[{username}] {custom_message}")
}

pub fn voice_line(tag: &str, icons: &str) -> String {
    format!("• {tag} {icons}")
}

pub fn role_not_found() -> CreateEmbed {
    embed("❌ Ruolo non trovato", ERROR)
        .description("Il ruolo configurato non esiste più in questo server.")
}

pub fn wrong_guild() -> CreateEmbed {
    embed("🚫 Server sbagliato", ERROR)
        .description("Questo comando funziona solo nel server configurato.")
}

pub fn not_in_guild() -> CreateEmbed {
    embed("🚫 Server sbagliato", ERROR)
        .description("Questo comando funziona solo se sei nel server configurato.")
}

pub fn expired() -> CreateEmbed {
    embed("⌛ Scaduto", WARNING).description("Questo fen è scaduto, rilancia /fen.")
}

pub fn already_running() -> CreateEmbed {
    embed("⏳ Calma", WARNING).description("Ti sto già fennando. Aspetta che finisca.")
}

pub fn cooldown(minutes: u64) -> CreateEmbed {
    embed("⏳ Non fare il Pertichini", WARNING).description(format!(
        "Tra **{minutes} minuti** potrai fennare di nuovo! ||coglione||"
    ))
}

pub fn spam_timeout() -> CreateEmbed {
    embed("🤬 Timeout", ERROR).description("Sei un faggot, te l'avevo detto che non dovevi fennare")
}

pub fn timeout_failed(error: &str) -> CreateEmbed {
    embed("❌ Timeout fallito", ERROR).description(truncate(
        &format!("Dioporco non ho i permessi per mettere il timeout a sto coglione: {error}"),
        DESCRIPTION_LIMIT,
    ))
}

pub fn error(error: &str) -> CreateEmbed {
    embed("💥 Errore", ERROR)
        .description(truncate(&format!("```\n{error}\n```"), DESCRIPTION_LIMIT))
}

pub fn progress(done: usize, total: usize) -> CreateEmbed {
    embed("📨 Fen in corso", INFO).description(format!("Inviati **{done}/{total}** DM…"))
}

pub fn summary(
    sent: usize,
    total: usize,
    role_name: &str,
    failed: usize,
    duration: Duration,
    voice: Option<&[String]>,
) -> CreateEmbed {
    let colour = if failed == 0 { SUCCESS } else { WARNING };
    let mut summary = embed("🔥 Fen completato", colour)
        .description(format!(
            "Ho fennato **{sent}/{total}** fagatron con il ruolo **{role_name}**"
        ))
        .field("📨 DM inviate", sent.to_string(), true)
        .field("❌ Fallite", failed.to_string(), true)
        .field("⏱ Durata", format_duration(duration), true);

    if let Some(lines) = voice {
        let value = if lines.is_empty() {
            "Nessuno".to_owned()
        } else {
            lines.join("\n")
        };
        summary = summary.field(
            "🔊 In vocale (esclusi)",
            truncate(&value, FIELD_LIMIT),
            false,
        );
    }

    summary
}

pub fn coming(tag: &str, when: Option<&str>) -> CreateEmbed {
    let mut announcement =
        embed("🕑 Sto arrivando", INFO).description(format!("**{tag}** sta arrivando"));
    if let Some(when) = when {
        announcement = announcement.field("Quando", truncate(when, FIELD_LIMIT), true);
    }
    announcement
}

pub fn coming_saved(when: Option<&str>) -> CreateEmbed {
    let mut saved = embed("✅ Arrivo registrato", SUCCESS).description("Ho avvisato il canale.");
    if let Some(when) = when {
        saved = saved.field("Quando", truncate(when, FIELD_LIMIT), true);
    }
    saved
}

pub fn coming_announce_failed() -> CreateEmbed {
    embed("⚠️ Avviso fallito", WARNING)
        .description("Ho registrato il tuo arrivo, ma non sono riuscito ad avvisare il canale.")
}

pub fn coming_list(entries: &[Coming]) -> CreateEmbed {
    let lines = entries
        .iter()
        .map(|entry| match &entry.when {
            Some(when) => format!("• **{}** → {when}", entry.tag),
            None => format!("• **{}** → adesso", entry.tag),
        })
        .collect::<Vec<_>>();

    let description = if lines.is_empty() {
        "Nessuno ha ancora detto che arriva.".to_owned()
    } else {
        truncate(&lines.join("\n"), DESCRIPTION_LIMIT)
    };

    embed("🕑 In arrivo", INFO).description(description)
}

fn member_lines(run: &Run) -> Vec<String> {
    run.sent
        .iter()
        .map(|tag| format!("✅ {tag}"))
        .chain(run.failed.iter().map(|tag| format!("❌ {tag} (DM chiusi)")))
        .collect()
}

pub fn member_page_count(run: &Run) -> usize {
    member_lines(run).len().div_ceil(MEMBERS_PER_PAGE).max(1)
}

pub fn member_list_page(run: &Run, page: usize) -> CreateEmbed {
    let lines = member_lines(run);
    let pages = member_page_count(run);
    let page = page.min(pages - 1);
    let start = page * MEMBERS_PER_PAGE;
    let end = (start + MEMBERS_PER_PAGE).min(lines.len());

    let description = if lines.is_empty() {
        "Nessun membro è stato fennato con successo.".to_owned()
    } else {
        format!("```\n{}\n```", lines[start..end].join("\n"))
    };

    embed("👥 Fagatrons", INFO)
        .description(description)
        .field("✅ Fennati", run.sent.len().to_string(), true)
        .field("❌ Falliti", run.failed.len().to_string(), true)
        .footer(CreateEmbedFooter::new(format!(
            "Pagina {}/{}",
            page + 1,
            pages
        )))
}

pub fn dry_run(recipients: &[String], voice: Option<&[String]>) -> CreateEmbed {
    let mut preview = embed("🧪 Dry run", INFO).description(format!(
        "**{}** membri riceverebbero il DM.",
        recipients.len()
    ));

    let list = if recipients.is_empty() {
        "Nessuno".to_owned()
    } else {
        recipients.join("\n")
    };
    preview = preview.field("Destinatari", truncate(&list, FIELD_LIMIT), false);

    if let Some(lines) = voice {
        let value = if lines.is_empty() {
            "Nessuno".to_owned()
        } else {
            lines.join("\n")
        };
        preview = preview.field(
            "🔊 In vocale (esclusi)",
            truncate(&value, FIELD_LIMIT),
            false,
        );
    }

    preview
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use serenity::all::ChannelId;

    use super::*;

    #[test]
    fn paginates_member_lists() {
        let mut run = Run {
            channel_id: ChannelId::new(1),
            sent: (0..45).map(|i| format!("user{i}")).collect(),
            failed: vec!["closed".into()],
            coming: Vec::new(),
            started_at: Instant::now(),
        };
        assert_eq!(member_page_count(&run), 2);

        run.sent.clear();
        run.failed.clear();
        assert_eq!(member_page_count(&run), 1);
        let _ = member_list_page(&run, 99);
    }

    #[test]
    fn parses_custom_ids() {
        let run = MessageId::new(42);
        assert_eq!(
            parse_id(&coming_button_id(run), COMING_BUTTON_PREFIX),
            Some(run)
        );
        assert_eq!(
            parse_id_with_page(&members_page_id(run, 3), MEMBERS_PAGE_PREFIX),
            Some((run, 3))
        );
        assert_eq!(parse_id("coming:42", COMING_MODAL_PREFIX), None);
        assert_eq!(parse_id("coming:not-a-number", COMING_BUTTON_PREFIX), None);
        assert_eq!(parse_id("coming:0", COMING_BUTTON_PREFIX), None);
    }

    #[test]
    fn truncates_by_chars() {
        assert_eq!(truncate("ciao", 10), "ciao");
        assert_eq!(truncate("ciaone", 5), "ciao…");
        assert_eq!(truncate("àèìòù", 3), "àè…");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(Duration::from_millis(1500)), "1.5s");
        assert_eq!(format_duration(Duration::from_secs(61)), "1m 1s");
    }
}
