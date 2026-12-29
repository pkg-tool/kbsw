//! Shared command-line presentation. Select the profile language before parsing.

use std::error::Error as _;
use std::fmt::Write as _;

use clap::builder::StyledStr;
use clap::error::{ContextKind, Error, ErrorFormatter, ErrorKind};
use clap::{Arg, ArgAction, Command, Parser};
use kbd53_i18n::text;

pub fn parse<T: Parser>() -> T {
    let mut command = T::command();
    // Include clap's generated help command, flags and inherited global options.
    command.build();
    localize(command)
        .try_get_matches()
        .and_then(|mut matches| T::from_arg_matches_mut(&mut matches))
        .unwrap_or_else(|error| error.apply::<Localized>().exit())
}

fn localize(mut command: Command) -> Command {
    command = command.mut_args(localize_arg);
    if command.get_name() == "help" {
        command = command.about(text::cli_help_command());
    }
    let mut template = format!("{{about-with-newline}}\n{}: {{usage}}", text::cli_usage());
    let mut usage = command
        .get_bin_name()
        .unwrap_or(command.get_name())
        .to_owned();
    let options = command
        .get_arguments()
        .any(|a| !a.is_positional() && !a.is_hide_set());
    if options {
        let _ = write!(usage, " [{}]", text::cli_options().to_uppercase());
    }
    if command.has_subcommands() {
        let name = text::cli_command_arg();
        if command.is_subcommand_required_set() {
            let _ = write!(usage, " <{name}>");
        } else {
            let _ = write!(usage, " [{name}]");
        }
        let _ = write!(template, "\n\n{}:\n{{subcommands}}", text::cli_commands());
    }
    for arg in command.get_positionals().filter(|a| !a.is_hide_set()) {
        let _ = write!(usage, " {arg}");
    }
    if command.get_positionals().any(|a| a.get_help().is_some()) {
        let _ = write!(template, "\n\n{}:\n{{positionals}}", text::cli_arguments());
    }
    if options {
        let _ = write!(template, "\n\n{}:\n{{options}}", text::cli_options());
    }
    command
        .help_template(template)
        .override_usage(usage)
        .mut_subcommands(localize)
}

fn localize_arg(arg: Arg) -> Arg {
    match arg.get_action() {
        ArgAction::Help => return arg.help(text::cli_help_flag()),
        ArgAction::Version => return arg.help(text::cli_version_flag()),
        _ if !arg.is_positional() => return arg,
        _ => {}
    }
    let values = arg.get_possible_values();
    if values.is_empty() {
        return arg;
    }
    let names = values.iter().map(|v| v.get_name()).collect::<Vec<_>>();
    let mut help = text::cli_choices(names.join(", "));
    if let [value] = arg.get_default_values() {
        let _ = write!(help, ". {}", text::cli_default(value.to_string_lossy()));
    }
    arg.hide_possible_values(true)
        .hide_default_value(true)
        .help(help)
}

// clap handles help, versions, output streams and exit codes. For invalid input
// use its structured diagnostics, independent of the wording of its formatter.
struct Localized;

impl ErrorFormatter for Localized {
    fn format_error(error: &Error<Self>) -> StyledStr {
        use ContextKind as C;
        use ErrorKind as E;

        let field = |kind| error.get(kind).map(ToString::to_string).unwrap_or_default();
        let arg = field(C::InvalidArg);
        let value = field(C::InvalidValue);
        let mut message = match error.kind() {
            E::InvalidSubcommand => text::cli_unknown_command(field(C::InvalidSubcommand)),
            E::UnknownArgument => text::cli_unexpected(arg),
            E::MissingSubcommand => text::cli_missing_command().into(),
            E::MissingRequiredArgument => text::cli_missing_argument(arg),
            E::InvalidValue if value.is_empty() => text::cli_missing_value(arg),
            E::InvalidValue | E::ValueValidation | E::TooManyValues => {
                text::cli_invalid_value(arg, value)
            }
            E::ArgumentConflict if field(C::PriorArg) == arg => text::cli_duplicate(arg),
            E::ArgumentConflict => text::cli_conflict(arg, field(C::PriorArg)),
            E::InvalidUtf8 => text::cli_utf8().into(),
            _ => text::cli_invalid_args().into(),
        };
        if let Some(source) = error.source() {
            let _ = write!(message, " {source}");
        }
        for kind in [C::ValidValue, C::ValidSubcommand] {
            let choices = field(kind);
            if !choices.is_empty() {
                let _ = write!(message, "\n{}", text::cli_choices(choices));
            }
        }
        for kind in [C::SuggestedArg, C::SuggestedSubcommand, C::SuggestedValue] {
            let suggestion = field(kind);
            if !suggestion.is_empty() {
                let _ = write!(message, "\n{}", text::cli_suggestion(suggestion));
            }
        }
        format!("{message}\n{}\n", text::cli_help_tip()).into()
    }
}
