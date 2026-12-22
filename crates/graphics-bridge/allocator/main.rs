mod binder;
mod request;

fn main() -> std::process::ExitCode {
    binder::serve()
}
