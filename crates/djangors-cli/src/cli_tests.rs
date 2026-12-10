use super::*;

#[test]
fn test_parse_new() {
    let args = vec!["dj", "new", "myproject"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::New { name, starter, ci } => {
            assert_eq!(name, "myproject");
            assert_eq!(starter, StarterKit::Minimal);
            assert!(ci.is_none());
        }
        _ => panic!("Expected Commands::New"),
    }
}

#[test]
fn test_parse_new_starters() {
    let cases = [
        ("minimal", StarterKit::Minimal),
        ("api", StarterKit::Api),
        ("htmx", StarterKit::Htmx),
        ("inertia", StarterKit::Inertia),
        ("saas", StarterKit::Saas),
    ];
    for (flag, expected) in cases {
        let cli = Cli::try_parse_from(["dj", "new", "myproject", "--starter", flag]).unwrap();
        match cli.command {
            Commands::New { name, starter, .. } => {
                assert_eq!(name, "myproject");
                assert_eq!(starter, expected);
            }
            _ => panic!("Expected Commands::New"),
        }
    }
}

#[test]
fn test_parse_new_invalid_starter() {
    let res = Cli::try_parse_from(["dj", "new", "myproject", "--starter", "unknown"]);
    assert!(res.is_err());
}

#[test]
fn test_parse_run_with_port() {
    let args = vec!["dj", "run", "--port", "9000"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Run { port, fast } => {
            assert_eq!(port, 9000);
            assert!(!fast);
        }
        _ => panic!("Expected Commands::Run"),
    }
}

#[test]
fn test_parse_run_default_port() {
    let args = vec!["dj", "run"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Run { port, fast } => {
            assert_eq!(port, 8000);
            assert!(!fast);
        }
        _ => panic!("Expected Commands::Run"),
    }
}

#[test]
fn test_parse_makemigrations_check() {
    let args = vec!["dj", "makemigrations", "--check"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Makemigrations {
            check,
            check_linear,
        } => {
            assert!(check);
            assert!(!check_linear);
        }
        _ => panic!("Expected Commands::Makemigrations"),
    }
}

#[test]
fn test_parse_createsuperuser() {
    let args = vec![
        "dj",
        "createsuperuser",
        "--username",
        "admin",
        "--email",
        "admin@example.com",
    ];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Createsuperuser {
            username,
            email,
            skip_validation,
        } => {
            assert_eq!(username, "admin");
            assert_eq!(email, "admin@example.com");
            assert!(!skip_validation);
        }
        _ => panic!("Expected Commands::Createsuperuser"),
    }
}

#[test]
fn test_parse_createsuperuser_skip_validation() {
    let args = vec![
        "dj",
        "createsuperuser",
        "--username",
        "admin",
        "--skip-validation",
    ];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Createsuperuser {
            username,
            email,
            skip_validation,
        } => {
            assert_eq!(username, "admin");
            assert_eq!(email, "");
            assert!(skip_validation);
        }
        _ => panic!("Expected Commands::Createsuperuser"),
    }
}

#[test]
fn test_parse_check_deploy() {
    let args = vec!["dj", "check", "--deploy"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Check { deploy } => {
            assert!(deploy);
        }
        _ => panic!("Expected Commands::Check"),
    }
}

#[test]
fn test_parse_dbshell() {
    let args = vec!["dj", "dbshell"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Dbshell => {}
        _ => panic!("Expected Commands::Dbshell"),
    }
}

#[test]
fn test_parse_sqlmigrate() {
    let args = vec!["dj", "sqlmigrate", "polls", "0001"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Sqlmigrate { app, migration } => {
            assert_eq!(app, "polls");
            assert_eq!(migration, "0001");
        }
        _ => panic!("Expected Commands::Sqlmigrate"),
    }
}

#[test]
fn test_parse_showmigrations() {
    let args = vec!["dj", "showmigrations"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Showmigrations => {}
        _ => panic!("Expected Commands::Showmigrations"),
    }
}

#[test]
fn test_parse_migrate_plan() {
    let args = vec!["dj", "migrate", "--plan"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Migrate {
            rollback,
            plan,
            fake,
        } => {
            assert_eq!(rollback, None);
            assert!(plan);
            assert!(!fake);
        }
        _ => panic!("Expected Commands::Migrate"),
    }
}

#[test]
fn test_parse_migrate_fake() {
    let args = vec!["dj", "migrate", "--fake"];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Migrate {
            rollback,
            plan,
            fake,
        } => {
            assert_eq!(rollback, None);
            assert!(!plan);
            assert!(fake);
        }
        _ => panic!("Expected Commands::Migrate"),
    }
}

#[test]
fn test_migrate_plan_and_fake_conflict() {
    let args = vec!["dj", "migrate", "--plan", "--fake"];
    assert!(Cli::try_parse_from(args).is_err());
}

#[test]
fn test_migrate_rollback_and_fake_conflict() {
    let args = vec!["dj", "migrate", "--rollback", "--fake"];
    assert!(Cli::try_parse_from(args).is_err());
}

#[test]
fn test_migrate_rollback_and_plan_conflict() {
    let args = vec!["dj", "migrate", "--rollback", "--plan"];
    assert!(Cli::try_parse_from(args).is_err());
}

#[test]
fn test_parse_openapi_typescript() {
    let args = vec![
        "dj",
        "openapi",
        "--typescript",
        "--output",
        "client.ts",
        "--title",
        "Blog API",
    ];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Openapi {
            typescript,
            output,
            title,
            api_version,
            api_prefix,
            model,
            routes,
        } => {
            assert!(routes.is_none());
            assert!(typescript);
            assert_eq!(output, Some(PathBuf::from("client.ts")));
            assert_eq!(title, "Blog API");
            assert_eq!(api_version, "0.1.0");
            assert_eq!(api_prefix, "/api");
            assert!(model.is_empty());
        }
        _ => panic!("Expected Commands::Openapi"),
    }
}

#[test]
fn test_parse_openapi_prefix_and_models() {
    let cli = Cli::try_parse_from([
        "dj",
        "openapi",
        "--api-prefix",
        "/v2",
        "--model",
        "Post",
        "--model",
        "User",
    ])
    .unwrap();
    match cli.command {
        Commands::Openapi {
            api_prefix, model, ..
        } => {
            assert_eq!(api_prefix, "/v2");
            assert_eq!(model, vec!["Post".to_string(), "User".to_string()]);
        }
        _ => panic!("Expected Commands::Openapi"),
    }
}

#[test]
fn test_parse_generate_resource() {
    let args = vec![
        "dj",
        "generate",
        "resource",
        "Post",
        "title:string",
        "body:text",
        "published:bool",
    ];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Generate {
            target: GenerateCommands::Resource { name, fields, app },
        } => {
            assert_eq!(name, "Post");
            assert_eq!(fields, vec!["title:string", "body:text", "published:bool"]);
            assert!(app.is_none());
        }
        _ => panic!("Expected Commands::Generate(Resource)"),
    }
}

#[test]
fn test_parse_inspectdb() {
    let args = vec![
        "dj",
        "inspectdb",
        "--database-url",
        "sqlite::memory:",
        "--app",
        "legacy",
    ];
    let cli = Cli::try_parse_from(args).unwrap();
    match cli.command {
        Commands::Inspectdb {
            database_url,
            output,
            app,
        } => {
            assert_eq!(database_url.as_deref(), Some("sqlite::memory:"));
            assert!(output.is_none());
            assert_eq!(app, "legacy");
        }
        _ => panic!("Expected Commands::Inspectdb"),
    }
}

#[test]
fn test_parse_seed() {
    let cli = Cli::try_parse_from(["dj", "seed"]).unwrap();
    match cli.command {
        Commands::Seed { force } => assert!(!force),
        _ => panic!("Expected Commands::Seed"),
    }
}

#[test]
fn test_parse_seed_force() {
    let cli = Cli::try_parse_from(["dj", "seed", "--force"]).unwrap();
    match cli.command {
        Commands::Seed { force } => assert!(force),
        _ => panic!("Expected Commands::Seed"),
    }
}

#[test]
fn test_parse_rotate_encryption_keys_defaults() {
    let cli = Cli::try_parse_from([
        "dj",
        "rotate-encryption-keys",
        "--model",
        "billing.PaymentMethod",
    ])
    .unwrap();
    match cli.command {
        Commands::RotateEncryptionKeys {
            model,
            batch,
            database_url,
        } => {
            assert_eq!(model, "billing.PaymentMethod");
            assert_eq!(batch, 500);
            assert!(database_url.is_none());
        }
        _ => panic!("Expected Commands::RotateEncryptionKeys"),
    }
}

#[test]
fn test_parse_rotate_encryption_keys_custom_batch() {
    let cli = Cli::try_parse_from([
        "dj",
        "rotate-encryption-keys",
        "--model",
        "users.Profile",
        "--batch",
        "100",
        "--database-url",
        "sqlite::memory:",
    ])
    .unwrap();
    match cli.command {
        Commands::RotateEncryptionKeys {
            model,
            batch,
            database_url,
        } => {
            assert_eq!(model, "users.Profile");
            assert_eq!(batch, 100);
            assert_eq!(database_url.as_deref(), Some("sqlite::memory:"));
        }
        _ => panic!("Expected Commands::RotateEncryptionKeys"),
    }
}

#[test]
fn test_parse_run_with_fast_flag() {
    let cli = Cli::try_parse_from(["dj", "run", "--port", "9000", "--fast"]).unwrap();
    match cli.command {
        Commands::Run { port, fast } => {
            assert_eq!(port, 9000);
            assert!(fast);
        }
        _ => panic!("Expected Commands::Run"),
    }
}

#[test]
fn test_parse_new_app_crate_flag() {
    let cli = Cli::try_parse_from(["dj", "new-app", "billing", "--crate"]).unwrap();
    match cli.command {
        Commands::NewApp { name, as_crate } => {
            assert_eq!(name, "billing");
            assert!(as_crate);
        }
        _ => panic!("Expected Commands::NewApp"),
    }
}

#[test]
fn test_parse_doctor() {
    let cli = Cli::try_parse_from(["dj", "doctor"]).unwrap();
    assert!(matches!(cli.command, Commands::Doctor));
}

#[test]
fn test_parse_test_with_workers_sqlite_fast_and_junit() {
    let cli = Cli::try_parse_from([
        "dj",
        "test",
        "--workers",
        "4",
        "--sqlite",
        "--fast",
        "--no-nextest",
        "--junit",
        "out.xml",
        "auth::",
    ])
    .unwrap();
    match cli.command {
        Commands::Test {
            workers,
            sqlite,
            postgres,
            fast,
            no_nextest,
            junit,
            args,
        } => {
            assert_eq!(workers, Some(4));
            assert!(sqlite);
            assert!(!postgres);
            assert!(fast);
            assert!(no_nextest);
            assert_eq!(junit, Some(PathBuf::from("out.xml")));
            assert_eq!(args, vec!["auth::".to_string()]);
        }
        _ => panic!("Expected Commands::Test"),
    }
}

#[test]
fn test_parse_makemigrations_check_linear_and_new_ci() {
    let cli_mig = Cli::try_parse_from(["dj", "makemigrations", "--check-linear"]).unwrap();
    match cli_mig.command {
        Commands::Makemigrations {
            check,
            check_linear,
        } => {
            assert!(!check);
            assert!(check_linear);
        }
        _ => panic!("Expected Commands::Makemigrations"),
    }

    let cli_new = Cli::try_parse_from([
        "dj",
        "new",
        "my_app",
        "--starter",
        "api",
        "--ci",
        "circleci",
    ])
    .unwrap();
    match cli_new.command {
        Commands::New { name, starter, ci } => {
            assert_eq!(name, "my_app");
            assert_eq!(starter, StarterKit::Api);
            assert_eq!(ci, Some(CiProvider::Circleci));
        }
        _ => panic!("Expected Commands::New"),
    }
}

#[test]
fn test_parse_check_types_and_db_snapshot() {
    let cli_ct = Cli::try_parse_from([
        "dj",
        "check-types",
        "-p",
        "djangors-orm",
        "--watch",
        "--all-targets",
        "--fast",
        "--clippy",
        "--changed",
        "--parallel-frontend",
    ])
    .unwrap();
    match cli_ct.command {
        Commands::CheckTypes {
            package,
            watch,
            all_targets,
            fast,
            clippy,
            changed,
            parallel_frontend,
        } => {
            assert_eq!(package, vec!["djangors-orm"]);
            assert!(watch);
            assert!(all_targets);
            assert!(fast);
            assert!(clippy);
            assert!(changed);
            assert!(parallel_frontend);
        }
        _ => panic!("Expected Commands::CheckTypes"),
    }

    let cli_save =
        Cli::try_parse_from(["dj", "db", "snapshot", "save", "before_mig", "--force"]).unwrap();
    match cli_save.command {
        Commands::Db {
            action:
                DbCommands::Snapshot {
                    action:
                        SnapshotCommands::Save {
                            name,
                            force,
                            database_url,
                        },
                },
        } => {
            assert_eq!(name, "before_mig");
            assert!(force);
            assert!(database_url.is_none());
        }
        _ => panic!("Expected Commands::Db Snapshot Save"),
    }

    let cli_restore =
        Cli::try_parse_from(["dj", "db", "snapshot", "restore", "before_mig"]).unwrap();
    assert!(matches!(
        cli_restore.command,
        Commands::Db {
            action: DbCommands::Snapshot {
                action: SnapshotCommands::Restore { .. }
            }
        }
    ));

    let cli_list = Cli::try_parse_from(["dj", "db", "snapshot", "list", "--all"]).unwrap();
    assert!(matches!(
        cli_list.command,
        Commands::Db {
            action: DbCommands::Snapshot {
                action: SnapshotCommands::List { all: true, .. }
            }
        }
    ));

    let cli_drop = Cli::try_parse_from(["dj", "db", "snapshot", "drop", "before_mig"]).unwrap();
    assert!(matches!(
        cli_drop.command,
        Commands::Db {
            action: DbCommands::Snapshot {
                action: SnapshotCommands::Drop { .. }
            }
        }
    ));

    let cli_prune = Cli::try_parse_from([
        "dj",
        "db",
        "snapshot",
        "prune",
        "--keep",
        "before_mig",
        "--all",
    ])
    .unwrap();
    assert!(matches!(
        cli_prune.command,
        Commands::Db {
            action: DbCommands::Snapshot {
                action: SnapshotCommands::Prune { all: true, .. }
            }
        }
    ));
}
