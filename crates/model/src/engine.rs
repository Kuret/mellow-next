use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Engine {
    Gecko,
    Chromium,
    WebKit,
    Ladybird,
    ChromiumUblock,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Self::Gecko => "Gecko",
            Self::Chromium => "Chromium",
            Self::WebKit => "WebKit",
            Self::Ladybird => "Ladybird",
            Self::ChromiumUblock => "Chromium + uBO",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [
            Self::Gecko,
            Self::Chromium,
            Self::WebKit,
            Self::Ladybird,
            Self::ChromiumUblock,
        ]
        .into_iter()
        .find(|engine| engine.name() == name)
    }
}

pub mod wire;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Blocking {
    None,
    BuiltIn,
    FullUbo,
}

#[derive(Debug, Clone, Copy)]
pub struct Adapter {
    pub engine: Engine,
    pub isolated: bool,
    pub blocker: Blocking,
    pub isolated_extensions: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Requirements {
    pub isolated: bool,
    pub blocking: bool,
    pub full_ubo: bool,
}

impl Adapter {
    pub fn qualifies(self, rules: Requirements) -> bool {
        (!rules.isolated
            || (self.isolated && (self.blocker != Blocking::FullUbo || self.isolated_extensions)))
            && (!rules.blocking || self.blocker != Blocking::None)
            && (!rules.full_ubo || self.blocker == Blocking::FullUbo)
    }
}

/// The caller supplies qualified adapters in platform preference order.
pub fn resolve(
    requested: Option<Engine>,
    available: &[Adapter],
    rules: Requirements,
) -> Option<Adapter> {
    let mut candidates = available.iter().copied().filter(|a| a.qualifies(rules));
    candidates
        .clone()
        .find(|a| Some(a.engine) == requested)
        .or_else(|| candidates.next())
}
