//! Synthetic shader cache and binding tables for pass-selection and cache tests.
//! `Fixture` owns a temporary P4K; all shader values are arbitrary test data.

use super::*;
use rspirv::binary::Assemble;
use rspirv::dr::{Builder, Operand};
use rspirv::spirv::{AddressingModel, Capability, Decoration, ExecutionModel, FunctionControl, MemoryModel, StorageClass};

pub(super) const PREFERRED: &str = "Shaders/Vulkan/PShaders/Demo@PreferredPS(GL0)(RT0).shcb";
pub(super) const FALLBACK: &str = "Shaders/Vulkan/PShaders/Demo@FallbackPS(GL0)(RT0).shcb";

pub(super) fn shader() -> Vec<u8> {
    let mut b = Builder::new();
    b.set_version(1, 0);
    b.capability(Capability::Shader);
    b.memory_model(AddressingModel::Logical, MemoryModel::GLSL450);
    let void = b.type_void();
    let float = b.type_float(32, None);
    let vec4 = b.type_vector(float, 4);
    let uniform_ptr = b.type_pointer(None, StorageClass::Uniform, vec4);
    let uniform = b.variable(uniform_ptr, None, StorageClass::Uniform, None);
    b.name(uniform, "SyntheticLight");
    let out_ptr = b.type_pointer(None, StorageClass::Output, vec4);
    let out = b.variable(out_ptr, None, StorageClass::Output, None);
    b.name(out, "SV_TARGET0");
    b.decorate(out, Decoration::Location, [Operand::LiteralBit32(0)]);
    let fn_ty = b.type_function(void, []);
    let main = b.begin_function(void, None, FunctionControl::NONE, fn_ty).unwrap();
    b.begin_block(None).unwrap();
    let v = b.load(vec4, None, uniform, None, []).unwrap();
    b.store(out, v, None, []).unwrap();
    b.ret().unwrap();
    b.end_function().unwrap();
    b.entry_point(ExecutionModel::Fragment, main, "main", [out]);
    let mut block = b"SHCB".to_vec();
    block.extend([0; 24]);
    block.extend(b.module().assemble().iter().flat_map(|w| w.to_le_bytes()));
    let size = block.len() as u32;
    block[16..20].copy_from_slice(&size.to_le_bytes());
    block
}

fn vertex_shader() -> Vec<u8> {
    let mut b = Builder::new();
    b.set_version(1, 0);
    b.capability(Capability::Shader);
    b.memory_model(AddressingModel::Logical, MemoryModel::GLSL450);
    let void = b.type_void();
    let float = b.type_float(32, None);
    let vec4 = b.type_vector(float, 4);
    let input_ptr = b.type_pointer(None, StorageClass::Input, vec4);
    let input = b.variable(input_ptr, None, StorageClass::Input, None);
    b.name(input, "POSITION");
    b.decorate(input, Decoration::Location, [Operand::LiteralBit32(0)]);
    let out_ptr = b.type_pointer(None, StorageClass::Output, vec4);
    let out = b.variable(out_ptr, None, StorageClass::Output, None);
    b.decorate(out, Decoration::BuiltIn, [Operand::BuiltIn(rspirv::spirv::BuiltIn::Position)]);
    let fn_ty = b.type_function(void, []);
    let main = b.begin_function(void, None, FunctionControl::NONE, fn_ty).unwrap();
    b.begin_block(None).unwrap();
    let position = b.load(vec4, None, input, None, []).unwrap();
    b.store(out, position, None, []).unwrap();
    b.ret().unwrap();
    b.end_function().unwrap();
    b.entry_point(ExecutionModel::Vertex, main, "main", [input, out]);
    let mut block = b"SHCB".to_vec();
    block.extend([0; 24]);
    block.extend(b.module().assemble().iter().flat_map(|w| w.to_le_bytes()));
    let size = block.len() as u32;
    block[16..20].copy_from_slice(&size.to_le_bytes());
    block
}

pub(super) fn table() -> Table {
    Table::parse(r#"{
        "family":"Demo", "forward":[{"entry":"PreferredPS","blend":"premultiplied"}],
        "fallback":{"entry":"FallbackPS","blend":"premultiplied"},
        "material_block":"MAT.", "stage_input_prefix":"in.", "view_prefixes":[],
        "palette":{"entries_prefix":"PAL[","words":{}}
    }"#).unwrap()
}

pub(super) fn sub() -> SubMaterial {
    crate::mtl::parse_mtl(&crate::test_xml::encode(r#"<Material Name="synthetic" Shader="Demo"/>"#))
        .unwrap().materials.remove(0)
}

pub(super) struct Fixture {
    pub graphs: ShaderGraphs,
    path: PathBuf,
}

impl Fixture {
    pub fn new(tag: &str, files: &[(&str, &[u8])], ext: &[(&str, &[u8])], tables: Vec<Table>) -> Self {
        // `temp_dir` follows `TMPDIR`, so a runner picks the place.
        let path = std::env::temp_dir().join(format!("sb-passes-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let vertex = vertex_shader();
        let mut files = files.to_vec();
        files.extend([
            ("Shaders/Vulkan/VShaders/Demo@FirstVS(GL0)(RT0).shcb", vertex.as_slice()),
            ("Shaders/Vulkan/VShaders/Demo@SecondVS(GL0)(RT0).shcb", vertex.as_slice()),
        ]);
        let pak = super::tests::stored_zip(&files);
        let ext = super::tests::stored_zip(ext);
        let data = super::tests::stored_zip(&[(VULKAN_PAK, &pak), (EXT_PAK, &ext)]);
        std::fs::write(path.join("Data.p4k"), data).unwrap();
        let p4k = MappedP4k::open(path.join("Data.p4k")).unwrap();
        let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
        graphs.shared.tables = tables;
        Self { graphs, path }
    }

    pub fn basic(tag: &str, files: &[(&str, &[u8])], tables: Vec<Table>) -> Self {
        Self::new(tag, files, &[("RunTime.ext", b"")], tables)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // A second panic while a failed assertion unwinds would abort the
        // test run and hide the assertion: report the cleanup error then.
        if let Err(e) = std::fs::remove_dir_all(&self.path) {
            if std::thread::panicking() {
                eprintln!("could not remove {}: {e}", self.path.display());
            } else {
                panic!("could not remove {}: {e}", self.path.display());
            }
        }
    }
}
