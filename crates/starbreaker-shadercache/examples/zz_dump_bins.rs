//! Scratch: decode every shader bin to <out>/<stem>.hlsl (not committed).
use starbreaker_shadercache::{ShaderPak, cfxb, hlsl};
fn main() {
    let mut a = std::env::args().skip(1);
    let p4k = a.next().unwrap();
    let out = std::path::PathBuf::from(a.next().unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let pak = ShaderPak::open_in_p4k(std::path::Path::new(&p4k)).unwrap();
    let stems: Vec<String> = pak.shader_bins().map(str::to_owned).collect();
    for s in stems {
        let r = pak.read_shader_bin(&s).map_err(|e| e.to_string()).and_then(|raw| {
            let bin = cfxb::parse(&raw).map_err(|e| e.to_string())?;
            hlsl::decode(&bin).map_err(|e| e.to_string())
        });
        match r { Ok(t) => std::fs::write(out.join(format!("{s}.hlsl")), t.replace(';', ";\n")).unwrap(), Err(e) => eprintln!("{s}: {e}") }
    }
}
