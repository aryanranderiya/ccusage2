use std::path::PathBuf;

use ccusage_adapter_common::roots::{self, RootsEnv};

const PRIME_AGENT_DIR_ENV: &str = "PRIME_AGENT_DIR";

pub(super) fn paths(custom_path: Option<&str>) -> Vec<PathBuf> {
    custom_path.and_then(roots::from_list).unwrap_or_else(|| {
        roots::resolve(RootsEnv::List(PRIME_AGENT_DIR_ENV), || {
            ccusage_core::cli::home::home_dir()
                .map(|home| home.join(".prime/agent/sessions"))
                .into_iter()
                .collect()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::{Environment, fs_fixture};

    #[test]
    fn resolves_flag_then_env_then_home_default() {
        let fixture = fs_fixture!({});
        let home = fixture.create_dir_all(".prime/agent/sessions");
        let env = fixture.create_dir_all("env-prime");
        let arg = fixture.create_dir_all("arg-prime");
        let root = Some(fixture.root().into());
        Environment::with_vars([("HOME", root.clone()), (PRIME_AGENT_DIR_ENV, None)]).run(|| {
            assert_eq!(paths(None), vec![home]);
        });
        Environment::with_vars([
            ("HOME", root),
            (PRIME_AGENT_DIR_ENV, Some(env.clone().into())),
        ])
        .run(|| {
            assert_eq!(paths(None), vec![env]);
            assert_eq!(paths(arg.to_str()), vec![arg]);
        });
    }

    #[test]
    fn missing_directory_yields_no_paths() {
        let fixture = fs_fixture!({});
        Environment::with_vars([
            ("HOME", Some(fixture.root().into())),
            (PRIME_AGENT_DIR_ENV, None),
        ])
        .run(|| {
            assert!(paths(None).is_empty());
        });
    }
}
