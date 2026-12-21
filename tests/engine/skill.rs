//! The Agent Skill names only commands and options that the command-line tool has.

use bagang::app::Cli;
use clap::CommandFactory;

const SKILL: &str = include_str!("../../skills/bagang/SKILL.md");

/// Every inline code span of the Skill that starts with `bagang `, as its words.
fn bagang_commands() -> Vec<Vec<&'static str>> {
    SKILL
        .split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|span| span.strip_prefix("bagang "))
        .map(|rest| rest.split_whitespace().collect())
        .collect()
}

/// Why the words after `bagang` are not a real command of the tool, or `None` when they are.
fn problem(words: &[&str]) -> Option<String> {
    let mut command = Cli::command();
    let mut at_subcommands = true;
    for word in words {
        if let Some(flag) = word.strip_prefix("--") {
            at_subcommands = false;
            if !command.get_arguments().any(|a| a.get_long() == Some(flag)) {
                return Some(format!(
                    "--{flag}, which `{}` does not have",
                    command.get_name()
                ));
            }
        } else if at_subcommands && command.has_subcommands() {
            match command.find_subcommand(word).cloned() {
                Some(next) => command = next,
                None => {
                    return Some(format!(
                        "{word}, which is not a subcommand of `{}`",
                        command.get_name()
                    ));
                }
            }
        } else {
            at_subcommands = false;
        }
    }
    None
}

#[test]
fn every_command_and_option_the_skill_names_exists_in_the_command_line_tool() {
    let commands = bagang_commands();
    assert!(commands.len() > 20, "the Skill names few commands");
    for words in commands {
        if let Some(problem) = problem(&words) {
            panic!("`bagang {}`: the Skill names {problem}", words.join(" "));
        }
    }
}

#[test]
fn a_made_up_command_subcommand_or_option_is_found() {
    for words in [
        vec!["frobnicate"],
        vec!["request", "frobnicate", "<id>"],
        vec!["category", "frobnicate", "<category>"],
        vec!["category", "rename", "<category>", "--frobnicate"],
        vec!["classify", "101", "--categry", "7"],
        vec!["category", "list", "frobnicate"],
        vec!["overview", "frobnicate"],
    ] {
        assert!(problem(&words).is_some(), "{words:?}");
    }
    for words in [
        vec!["request", "approve", "<id>"],
        vec!["category", "rename", "<category>", "<name>", "--preview"],
        vec!["classify", "101", "--category", "7", "--only-this"],
    ] {
        assert!(problem(&words).is_none(), "{words:?}");
    }
}

#[test]
fn every_mcp_tool_the_skill_names_exists_in_the_server() {
    let server = include_str!("../../src/server/agent/mcp.rs");
    let table: Vec<&str> = SKILL
        .lines()
        .skip_while(|line| !line.starts_with("| Operation"))
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .collect();
    assert_eq!(table.len(), 11, "the table lists the operations");
    for row in table {
        let tool = row.split('|').nth(3).unwrap().split('`').nth(1).unwrap();
        assert!(
            server.contains(&format!("name = \"{tool}\"")),
            "the Skill names the MCP tool {tool}, which the server does not have"
        );
    }
}
