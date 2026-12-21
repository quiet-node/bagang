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

#[test]
fn every_command_and_option_the_skill_names_exists_in_the_command_line_tool() {
    let commands = bagang_commands();
    assert!(commands.len() > 20, "the Skill names few commands");
    for words in commands {
        let mut command = Cli::command();
        let mut at_subcommands = true;
        for word in &words {
            if at_subcommands && let Some(next) = command.find_subcommand(word).cloned() {
                command = next;
            } else if let Some(flag) = word.strip_prefix("--") {
                at_subcommands = false;
                assert!(
                    command.get_arguments().any(|a| a.get_long() == Some(flag)),
                    "`bagang {}`: the Skill names --{flag}, which `{}` does not have",
                    words.join(" "),
                    command.get_name()
                );
            } else {
                at_subcommands = false;
            }
        }
        assert!(
            Cli::command().find_subcommand(words[0]).is_some(),
            "the Skill names `bagang {}`, which is not a command",
            words[0]
        );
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
