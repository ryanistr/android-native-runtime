// Only for temporary test archives. Never use a developer or release key.
pub fn sign(path: &std::path::Path, other: bool) {
    let dir = path.parent().unwrap().join(if other {".other"} else {".test"});
    std::fs::create_dir_all(&dir).unwrap();
    let run = |program: &str, args: &[&str]| {
        let result = std::process::Command::new(program).current_dir(&dir).args(args).output().unwrap();
        assert!(result.status.success(), "{program}: {}", String::from_utf8_lossy(&result.stderr));
    };
    if !dir.join("key.der").exists() {
        run("openssl", &["req","-x509","-nodes","-newkey","rsa:2048","-subj","/CN=Fixture","-keyout","key.pem","-out","cert.pem"]);
        run("openssl",&["pkcs8","-topk8","-nocrypt","-in","key.pem","-outform","DER","-out","key.der"]);
    }
    run("apksigner",&["sign","--min-sdk-version","24","--key","key.der","--cert","cert.pem","--v1-signing-enabled","false","--v4-signing-enabled","false",path.canonicalize().unwrap().to_str().unwrap()]);
}
