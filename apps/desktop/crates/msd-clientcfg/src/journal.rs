//! Records which assistant entries this app added so uninstall can undo only those.

#[derive(Debug, Clone, Default)]
pub struct Journal {
    pub entries: Vec<String>,
}

impl Journal {
    pub fn record(&mut self, client: &str) {
        if !self.entries.iter().any(|item| item == client) {
            self.entries.push(client.to_string());
        }
    }
}
