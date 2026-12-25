mod bridge;
mod instance;
mod process;
mod session;

use std::collections::BTreeMap;

use nictus_gateway::{AgentGame, VideoCapabilities};

use crate::config::Config;

pub use self::{
    instance::{Game, GameDefinition},
    process::{GameProcess, activate_window, is_window_open},
};

/// Validated set of games exposed by one Agent.
#[derive(Clone)]
pub struct GameCatalog {
    games: BTreeMap<String, GameDefinition>,
}

impl GameCatalog {
    /// Builds the game catalog from the Agent configuration.
    pub fn from_config(config: &Config) -> Self {
        Self {
            games: config
                .capture
                .games
                .iter()
                .map(|game| (game.id.clone(), game.clone()))
                .collect(),
        }
    }

    /// Returns every game advertised by this Agent.
    pub fn games(&self, capabilities: &VideoCapabilities) -> Vec<AgentGame> {
        self.games
            .values()
            .map(|game| AgentGame {
                id: game.id.clone(),
                name: game.display_name(),
                integration: game.integration,
                capabilities: capabilities.clone(),
            })
            .collect()
    }

    /// Returns the game definition registered under one identifier.
    pub fn get(&self, id: &str) -> Option<GameDefinition> {
        self.games.get(id).cloned()
    }
}
