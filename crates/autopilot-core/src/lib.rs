//! Núcleo do Autopilot: seleção de issues, estado, travas, fases e GitHub.
//!
//! O formato do estado (schema 2), os caminhos e os códigos de saída são os do
//! controlador original em shell e Python. As suítes em `tests/contract` são as
//! mesmas que o cobriam.

pub mod assets;
pub mod ci;
pub mod claude;
pub mod codex;
pub mod controller;
pub mod error;
pub mod github;
pub mod json;
pub mod lock;
pub mod mem;
pub mod merge;
pub mod order;
pub mod planning;
pub mod platform;
pub mod proc;
pub mod report;
pub mod state;
pub mod trust;
pub mod usage;
pub mod watch;

pub use error::{Res, Stop};
