use super::*;

pub fn run(args: &[String]) -> i32 {
    let mut subcommand: Option<String> = None;
    let mut target = default_target();
    let mut data_path = default_data();
    let mut check = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "generate" | "check" => {
                let value = args[index].clone();
                if value == "check" {
                    check = true;
                }
                subcommand = Some(value);
                index += 1;
            }
            "--check" => {
                check = true;
                subcommand = Some("check".to_string());
                index += 1;
            }
            "--target" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("hypr rules: --target needs a value");
                    return 2;
                };
                target = PathBuf::from(value);
                index += 2;
            }
            "--data" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("hypr rules: --data needs a value");
                    return 2;
                };
                data_path = PathBuf::from(value);
                index += 2;
            }
            other if other.starts_with("--target=") => {
                target = PathBuf::from(&other["--target=".len()..]);
                index += 1;
            }
            other if other.starts_with("--data=") => {
                data_path = PathBuf::from(&other["--data=".len()..]);
                index += 1;
            }
            "-h" | "--help" => {
                println!("{}", usage());
                return 0;
            }
            other => {
                eprintln!("hypr rules: unexpected argument: {other}");
                return 2;
            }
        }
    }
    let _ = subcommand;
    let data = match load_data(&data_path) {
        Ok(data) => data,
        Err(error) => {
            eprintln!("hypr rules: {error}");
            return 1;
        }
    };
    let fragments = match render_fragments(&data) {
        Ok(fragments) => fragments,
        Err(error) => {
            eprintln!("hypr rules: {error}");
            return 1;
        }
    };
    if !check {
        return match write_fragments(&target, &fragments) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("hypr rules: {error}");
                1
            }
        };
    }
    let second = match render_fragments(&data) {
        Ok(fragments) => fragments,
        Err(error) => {
            eprintln!("hypr rules: {error}");
            return 1;
        }
    };
    let mut problems = Vec::new();
    if fragments != second {
        problems.push("render is not deterministic".to_string());
    }
    problems.extend(self_consistency_problems(&fragments));
    problems.extend(duplicate_key_problems(&fragments));
    problems.extend(check_reproduced(&fragments));
    if target.exists() {
        problems.extend(local_problems(&target, &fragments));
    } else {
        println!(
            "rules local: no rules directory at {}; skipped local comparison",
            target.display()
        );
    }
    for problem in &problems {
        eprintln!("hypr rules: {problem}");
    }
    if !problems.is_empty() {
        eprintln!("hypr rules: {} problem(s)", problems.len());
        return 1;
    }
    println!("check: hypr rules ok ({} fragments)", fragments.len());
    0
}
