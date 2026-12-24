use ccusage_adapter_common::source::{
    EntryDescriptor, EntrySource, LoadContext, SessionScope, SessionShape,
};
use ccusage_adapter_pi::NamedStore;
use ccusage_core::{LoadedEntry, Result, cli::AgentCommandArgs};

mod paths;

pub struct Prime;

pub static SOURCE: Prime = Prime;

/// Prime-agent writes pi-format session stores, so the pi adapter reads them.
impl EntrySource for Prime {
    fn descriptor(&self) -> EntryDescriptor {
        EntryDescriptor {
            session: SessionShape::WithActivity,
            unified_project_path: true,
            session_scope: SessionScope::Project,
            ..EntryDescriptor::standard("prime", "Prime Agent")
        }
    }

    fn load_entries(&self, cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
        NamedStore::new("prime", paths::paths(cx.options.prime_path)).load_entries(cx)
    }
}

pub fn run(args: AgentCommandArgs) -> Result<()> {
    SOURCE.run_focused(args)
}
