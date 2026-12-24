use std::path::PathBuf;

use ccusage_adapter_common::roots::{self, RootsEnv};

const FX_HOME_ENV: &str = "FX_HOME";

pub(super) fn paths(custom_path: Option<&str>) -> Vec<PathBuf> {
    custom_path.and_then(roots::from_list).unwrap_or_else(|| {
        roots::resolve(RootsEnv::List(FX_HOME_ENV), || {
            ccusage_core::cli::home::home_dir()
                .map(|home| home.join(".fx"))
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
        let home = fixture.create_dir_all(".fx");
        let env = fixture.create_dir_all("env-fx");
        let arg = fixture.create_dir_all("arg-fx");
        let root = Some(fixture.root().into());
        Environment::with_vars([("HOME", root.clone()), (FX_HOME_ENV, None)]).run(|| {
            assert_eq!(paths(None), vec![home]);
        });
        Environment::with_vars([("HOME", root), (FX_HOME_ENV, Some(env.clone().into()))]).run(
            || {
                assert_eq!(paths(None), vec![env]);
                assert_eq!(paths(arg.to_str()), vec![arg]);
            },
        );
    }

    #[test]
    fn missing_directory_yields_no_paths() {
        let fixture = fs_fixture!({});
        Environment::with_vars([("HOME", Some(fixture.root().into())), (FX_HOME_ENV, None)]).run(
            || {
                assert!(paths(None).is_empty());
            },
        );
    }
}
