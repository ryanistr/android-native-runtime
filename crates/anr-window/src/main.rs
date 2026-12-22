use std::ffi::{c_char, c_int, CString};

extern "C" {
    fn anr_window_main(argc: c_int, argv: *mut *mut c_char) -> c_int;
}

fn main() {
    let args: Vec<CString> = std::env::args()
        .map(|arg| CString::new(arg).expect("argument contains NUL"))
        .collect();
    let mut pointers: Vec<*mut c_char> = args.iter().map(|arg| arg.as_ptr() as *mut c_char).collect();
    pointers.push(std::ptr::null_mut());
    let code = unsafe { anr_window_main(args.len() as c_int, pointers.as_mut_ptr()) };
    std::process::exit(code);
}
