use std::fmt::Display;

/// Purpose: Let a script tell the kinds of result apart without reading text.
/// Reference: Req: CLI-007, SAFE-009, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Success = 0,
    /// An assertion of a scenario failed.
    Failed = 1,
    /// The command line, a file or a name in it is wrong. Nothing was simulated.
    Configuration = 2,
    /// The simulation stopped before the requested end, or hit behavior without a model.
    Simulation = 3,
    /// The observations do not decide an assertion.
    Inconclusive = 4,
    /// This build lacks a part that the command needs.
    Unavailable = 5,
}

/// The table that `help` prints.
pub const TABLE: &str = "\
Exit status:
  0  success
  1  an assertion failed
  2  error in the command line, a file or the configuration
  3  simulation error, or a stop before the requested end
  4  inconclusive: the observations do not decide an assertion
  5  not available in this build
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub exit: Exit,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, Failure>;

/// An error in what the user supplied.
pub fn config(message: impl Display) -> Failure {
    Failure {
        exit: Exit::Configuration,
        message: message.to_string(),
    }
}

/// An error of the simulation.
pub fn simulation(message: impl Display) -> Failure {
    Failure {
        exit: Exit::Simulation,
        message: message.to_string(),
    }
}

/// Writes a line to standard error. A closed standard error is no reason to end a simulation,
/// which `eprintln!` would do.
macro_rules! say {
    ($($text:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($text)*);
    }};
}

/// What a finished command prints and returns.
#[derive(Debug)]
pub struct Outcome {
    /// Text for standard output.
    pub text: String,
    pub exit: Exit,
    /// Explains an exit status other than success on standard error.
    pub note: Option<String>,
}

impl From<String> for Outcome {
    fn from(text: String) -> Self {
        Outcome {
            text,
            exit: Exit::Success,
            note: None,
        }
    }
}
