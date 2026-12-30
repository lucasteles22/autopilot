use std::fmt;

/// Parada do laço com o código de saída do contrato.
///
/// 3 é erro do laço, retomável e sem registro. 64 a 69 e 75 seguem o contrato
/// de `autopilot state`. 128+N é interrupção por sinal.
#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    pub code: i32,
    pub message: String,
}

pub type Res<T> = Result<T, Stop>;

impl Stop {
    pub fn new(message: impl Into<String>) -> Self {
        Self::with(3, message)
    }

    pub fn with(code: i32, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    pub fn interrupted(&self) -> bool {
        self.code > 128
    }
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Stop {}

impl From<std::io::Error> for Stop {
    fn from(e: std::io::Error) -> Self {
        Self::new(e.to_string())
    }
}

impl From<serde_json::Error> for Stop {
    fn from(e: serde_json::Error) -> Self {
        Self::new(format!("JSON inválido: {e}"))
    }
}
