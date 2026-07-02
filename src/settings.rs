// Stub for Phase 3: Settings struct with confy load/store.
// Not implemented in Phase 1.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct Settings {
    pub selected_apps: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            selected_apps: vec![
                "com.google.Chrome".to_string(),
                "us.zoom.xos".to_string(),
            ],
        }
    }
}
