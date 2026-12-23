use std::fs;

#[test]
fn shell_completions_cover_cli_commands_and_subcommands() {
    let bash = fs::read_to_string("completions/omabot.bash").unwrap();
    let zsh = fs::read_to_string("completions/_omabot").unwrap();
    let fish = fs::read_to_string("completions/omabot.fish").unwrap();
    let main = fs::read_to_string("src/main.rs").unwrap();
    let dispatch = main
        .split_once("let result = match args.first().map(String::as_str)")
        .unwrap()
        .1
        .split_once("Some(other) =>")
        .unwrap()
        .0;
    let mut expected = dispatch
        .lines()
        .filter_map(|line| line.split_once("=>").map(|(pattern, _)| pattern))
        .filter(|pattern| pattern.contains("Some("))
        .flat_map(|pattern| {
            pattern
                .split_once("Some(")
                .unwrap()
                .1
                .split_once(')')
                .unwrap()
                .0
                .split('"')
                .enumerate()
                .filter_map(|(index, part)| (index % 2 == 1).then_some(part.to_owned()))
        })
        .filter(|command| !matches!(command.as_str(), "-h" | "-V"))
        .collect::<Vec<_>>();
    let mut fish_commands = fish
        .split_once("-a '")
        .unwrap()
        .1
        .split_once('\'')
        .unwrap()
        .0
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    expected.sort();
    expected.dedup();

    let bash_commands = bash
        .split_once("commands='")
        .unwrap()
        .1
        .split_once('\'')
        .unwrap()
        .0
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let zsh_commands = zsh
        .split_once("root_commands=(")
        .unwrap()
        .1
        .split_once(')')
        .unwrap()
        .0
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut bash_commands = bash_commands;
    let mut zsh_commands = zsh_commands;
    bash_commands.sort();
    bash_commands.dedup();
    zsh_commands.sort();
    zsh_commands.dedup();
    fish_commands.sort();
    fish_commands.dedup();
    assert_eq!(bash_commands, expected, "comandos Bash desactualizados");
    assert_eq!(zsh_commands, expected, "comandos Zsh desactualizados");
    assert_eq!(fish_commands, expected, "comandos Fish desactualizados");
    assert!(
        bash_commands.iter().any(|command| command == "web"),
        "falta el comando web en Bash"
    );

    for (script, nested) in [(&bash, "subcommands='"), (&zsh, "subcommands=(")] {
        assert!(script.contains(nested));
        for subcommand in ["path", "show", "create", "prune", "activar", "desactivar"] {
            assert!(script.contains(subcommand), "falta {subcommand}");
        }
    }
}
