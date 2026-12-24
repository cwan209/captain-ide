/// What an agent does right now, as far as its role and its tools show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Activity {
    Coding,
    Testing,
    /// A test failed and nothing was changed since.
    Debugging,
    Checking,
    Planning,
    Reading,
}
