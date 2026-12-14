pub const BUTTON_ID: &str = "show_called_members";
pub const BUTTON_LABEL: &str = "Mostra fagatrons";
pub const ROLE_NOT_FOUND: &str = "Role not found";
pub const TIMEOUT_REASON: &str = "Spam del comando fen";
pub const NO_MEMBERS: &str = "Nessun membro è stato fennato con successo.";
pub const WRONG_GUILD: &str = "Questo comando funziona solo nel server configurato.";
pub const ALREADY_RUNNING: &str = "Calma, ti sto già fennando. Aspetta che finisca.";

pub fn spam_timeout() -> &'static str {
    "Sei un faggot, te l'avevo detto che non dovevi fennare"
}

pub fn timeout_failed(error: &str) -> String {
    format!("Dioporco non ho i permessi per mettere il timeout a sto coglione: {error}")
}

pub fn cooldown(minutes: u64) -> String {
    format!("Non fare il Pertichini, tra {minutes} minuti potrai fennare di nuovo! ||coglione||")
}

pub fn dm_content(username: &str, custom_message: &str) -> String {
    format!("[{username}] {custom_message}")
}

pub fn summary(count: usize, role_name: &str) -> String {
    format!("Ho fennato {count} fagatron con il ruolo {role_name}")
}

pub fn member_list(list: &str) -> String {
    format!("**Membri fennati:**\n```\n{list}\n```")
}

pub fn error(error: &str) -> String {
    format!("Errore: {error}")
}
