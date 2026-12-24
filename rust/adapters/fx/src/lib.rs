use ccusage_adapter_common::source::{Detection, EntryDescriptor, EntrySource, LoadContext};
use ccusage_core::{LoadedEntry, Result, cli::AgentCommandArgs};

mod loader;
mod parser;
mod paths;

pub struct Fx;

pub static SOURCE: Fx = Fx;

impl EntrySource for Fx {
    fn descriptor(&self) -> EntryDescriptor {
        EntryDescriptor {
            detection: Detection::NonEmptyOrHasData(loader::has_data),
            ..EntryDescriptor::standard("fx", "fx")
        }
    }

    fn load_entries(&self, cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
        loader::load_entries(cx)
    }
}

pub fn run(args: AgentCommandArgs) -> Result<()> {
    SOURCE.run_focused(args)
}
