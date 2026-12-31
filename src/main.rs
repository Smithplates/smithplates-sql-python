fn main() -> std::process::ExitCode {
    smithplates_sql_core::cli::run::<smithplates_sql_python::Generator>(env!("CARGO_PKG_VERSION"))
}
