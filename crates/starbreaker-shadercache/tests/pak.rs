//! `ShaderPak` over a synthetic, stored (uncompressed) ZIP built by the test.
//!
//! Regression: permutations that share a shader and entry point but differ in
//! their masks must each read back their *own* module.

use starbreaker_shadercache::{ShaderPak, Stage};

/// Minimal stored-ZIP writer: local headers, central directory, end record.
fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let crc = crc.sum();
        let offset = out.len() as u32;
        let size = data.len() as u32;

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u32.to_le_bytes()); // time + date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // made by
        central.extend_from_slice(&20u16.to_le_bytes()); // needed
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// An `SHCB` block whose payload is a recognisable marker.
fn shcb(marker: u8) -> Vec<u8> {
    let mut b = b"SHCB".to_vec();
    b.extend_from_slice(&[0u8; 24]);
    b.extend_from_slice(&[marker; 8]);
    let size = b.len() as u32;
    b[16..20].copy_from_slice(&size.to_le_bytes());
    b
}

#[test]
fn each_mask_variant_reads_its_own_module() {
    let a = shcb(0xA1);
    let b = shcb(0xB2);
    let c = shcb(0xC3);
    let zip = stored_zip(&[
        ("Shaders/Vulkan/PShaders/Fam@FamPS(GL1)(RT0).shcb", &a),
        ("Shaders/Vulkan/PShaders/Fam@FamPS(GL2)(RT0).shcb", &b),
        ("Shaders/Vulkan/PShaders/Fam@FamPS(GL2)(RT4).shcb", &c),
    ]);
    let path = std::env::temp_dir().join(format!("sbc-pak-{}.pak", std::process::id()));
    std::fs::write(&path, &zip).unwrap();

    let pak = ShaderPak::open(&path).expect("opens");
    assert_eq!(pak.len(), 3);
    for perm in pak.permutations() {
        let want = match (perm.masks.gl, perm.masks.rt) {
            (Some(1), _) => &a,
            (Some(2), Some(0)) => &b,
            (Some(2), Some(4)) => &c,
            other => panic!("unexpected masks {other:?}"),
        };
        assert_eq!(&pak.read_block(perm).expect("reads"), want, "{}", perm.path);
        assert_eq!(perm.stage, Stage::Pixel);
    }

    std::fs::remove_file(&path).ok();
}

/// A fragment module with `uniforms` members in `PER_MATERIAL` (set 1) and
/// `textures` 2D textures in set 1, wrapped in an `SHCB` block.
fn shcb_with_material_interface(uniforms: u32, textures: u32) -> Vec<u8> {
    use rspirv::binary::Assemble;
    use rspirv::dr::{Builder, Operand};
    use rspirv::spirv::{
        AddressingModel, Capability, Decoration, Dim, ExecutionModel, FunctionControl,
        ImageFormat, MemoryModel, StorageClass,
    };
    let mut b = Builder::new();
    b.set_version(1, 0);
    b.capability(Capability::Shader);
    b.memory_model(AddressingModel::Logical, MemoryModel::GLSL450);
    let void = b.type_void();
    let f32_ty = b.type_float(32, None);
    let vec4 = b.type_vector(f32_ty, 4);
    let mut interface = Vec::new();
    if uniforms > 0 {
        let block = b.type_struct((0..uniforms).map(|_| vec4).collect::<Vec<_>>());
        b.decorate(block, Decoration::Block, []);
        for i in 0..uniforms {
            b.member_name(block, i, format!("u{i}"));
            b.member_decorate(block, i, Decoration::Offset, [Operand::LiteralBit32(i * 16)]);
        }
        let ptr = b.type_pointer(None, StorageClass::Uniform, block);
        let var = b.variable(ptr, None, StorageClass::Uniform, None);
        b.name(var, "PER_MATERIAL");
        b.decorate(var, Decoration::DescriptorSet, [Operand::LiteralBit32(1)]);
        b.decorate(var, Decoration::Binding, [Operand::LiteralBit32(35)]);
    }
    let image = b.type_image(f32_ty, Dim::Dim2D, 0, 0, 0, 1, ImageFormat::Unknown, None);
    let ptr = b.type_pointer(None, StorageClass::UniformConstant, image);
    for i in 0..textures {
        let var = b.variable(ptr, None, StorageClass::UniformConstant, None);
        b.name(var, format!("tex{i}"));
        b.decorate(var, Decoration::DescriptorSet, [Operand::LiteralBit32(1)]);
        b.decorate(var, Decoration::Binding, [Operand::LiteralBit32(40 + i)]);
        interface.push(var);
    }
    let fn_ty = b.type_function(void, []);
    let main = b.begin_function(void, None, FunctionControl::NONE, fn_ty).unwrap();
    b.begin_block(None).unwrap();
    b.ret().unwrap();
    b.end_function().unwrap();
    b.entry_point(ExecutionModel::Fragment, main, "main", &interface);
    let mut out = b"SHCB".to_vec();
    out.extend_from_slice(&[0u8; 24]);
    out.extend(b.module().assemble().into_iter().flat_map(|w| w.to_le_bytes()));
    let size = out.len() as u32;
    out[16..20].copy_from_slice(&size.to_le_bytes());
    out
}

fn open_pak(tag: &str, files: &[(&str, &[u8])]) -> (ShaderPak, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!("sbc-pak-{tag}-{}.pak", std::process::id()));
    std::fs::write(&path, stored_zip(files)).unwrap();
    (ShaderPak::open(&path).expect("opens"), path)
}

#[test]
fn equal_mask_ties_go_to_the_pass_reading_the_most_material_state() {
    let main = shcb_with_material_interface(4, 6);
    let depth = shcb_with_material_interface(4, 2);
    let helper = shcb_with_material_interface(0, 0);
    // Two orders, so pak order cannot be what decides.
    for (tag, files) in [
        ("tie-a", [
            ("Shaders/Vulkan/PShaders/Fam@DepthPassPS(GL4).shcb", depth.as_slice()),
            ("Shaders/Vulkan/PShaders/Fam@CommonHelperPS(GL4).shcb", helper.as_slice()),
            ("Shaders/Vulkan/PShaders/Fam@MainPS(GL4).shcb", main.as_slice()),
        ]),
        ("tie-b", [
            ("Shaders/Vulkan/PShaders/Fam@MainPS(GL4).shcb", main.as_slice()),
            ("Shaders/Vulkan/PShaders/Fam@CommonHelperPS(GL4).shcb", helper.as_slice()),
            ("Shaders/Vulkan/PShaders/Fam@DepthPassPS(GL4).shcb", depth.as_slice()),
        ]),
    ] {
        let (pak, path) = open_pak(tag, &files);
        let (perm, missing, extra) = pak
            .select_stage("Fam", Stage::Pixel, 0x4)
            .expect("reflects")
            .expect("a candidate");
        assert_eq!((perm.entry.as_str(), missing, extra), ("MainPS", 0, 0), "{tag}");
        std::fs::remove_file(&path).ok();
    }
}

#[test]
fn mask_fit_still_outranks_interface_size() {
    let rich = shcb_with_material_interface(8, 8);
    let lean = shcb_with_material_interface(1, 1);
    let (pak, path) = open_pak("fit", &[
        // richer, but carries an extra bit the material did not ask for
        ("Shaders/Vulkan/PShaders/Fam@RichPS(GL6).shcb", rich.as_slice()),
        ("Shaders/Vulkan/PShaders/Fam@LeanPS(GL4).shcb", lean.as_slice()),
    ]);
    let (perm, _, extra) = pak.select_stage("Fam", Stage::Pixel, 0x4).unwrap().unwrap();
    assert_eq!((perm.entry.as_str(), extra), ("LeanPS", 0));
    std::fs::remove_file(&path).ok();
}

/// A module of `model` with `Input`/`Output` variables at the given locations
/// and `bindings` extra set-0 uniform blocks, wrapped in an `SHCB` block.
fn shcb_with_io(
    model: rspirv::spirv::ExecutionModel,
    inputs: &[u32],
    outputs: &[u32],
    bindings: u32,
) -> Vec<u8> {
    use rspirv::binary::Assemble;
    use rspirv::dr::{Builder, Operand};
    use rspirv::spirv::{AddressingModel, Capability, Decoration, FunctionControl, MemoryModel, StorageClass};
    let mut b = Builder::new();
    b.set_version(1, 0);
    b.capability(Capability::Shader);
    b.memory_model(AddressingModel::Logical, MemoryModel::GLSL450);
    let void = b.type_void();
    let f32_ty = b.type_float(32, None);
    let vec4 = b.type_vector(f32_ty, 4);
    let mut interface = Vec::new();
    for (class, locs) in [(StorageClass::Input, inputs), (StorageClass::Output, outputs)] {
        let ptr = b.type_pointer(None, class, vec4);
        for &loc in locs {
            let var = b.variable(ptr, None, class, None);
            b.name(var, format!("{class:?}{loc}"));
            b.decorate(var, Decoration::Location, [Operand::LiteralBit32(loc)]);
            interface.push(var);
        }
    }
    let block = b.type_struct([vec4]);
    b.decorate(block, Decoration::Block, []);
    b.member_decorate(block, 0, Decoration::Offset, [Operand::LiteralBit32(0)]);
    let ptr = b.type_pointer(None, StorageClass::Uniform, block);
    for i in 0..bindings {
        let var = b.variable(ptr, None, StorageClass::Uniform, None);
        b.decorate(var, Decoration::DescriptorSet, [Operand::LiteralBit32(0)]);
        b.decorate(var, Decoration::Binding, [Operand::LiteralBit32(i)]);
    }
    let fn_ty = b.type_function(void, []);
    let main = b.begin_function(void, None, FunctionControl::NONE, fn_ty).unwrap();
    b.begin_block(None).unwrap();
    b.ret().unwrap();
    b.end_function().unwrap();
    b.entry_point(model, main, "main", &interface);
    let mut out = b"SHCB".to_vec();
    out.extend_from_slice(&[0u8; 24]);
    out.extend(b.module().assemble().into_iter().flat_map(|w| w.to_le_bytes()));
    let size = out.len() as u32;
    out[16..20].copy_from_slice(&size.to_le_bytes());
    out
}

#[test]
fn linked_selection_requires_outputs_that_feed_the_consumer() {
    use rspirv::spirv::ExecutionModel::{Fragment, Vertex};
    let ps = shcb_with_io(Fragment, &[0, 1, 2, 5], &[0], 0);
    let main_vs = shcb_with_io(Vertex, &[], &[0, 1, 2, 3, 4, 5], 1);
    // Busier, but its outputs cannot feed the pixel shader.
    let helper_vs = shcb_with_io(Vertex, &[], &[0, 1, 2], 6);
    let (pak, path) = open_pak("link", &[
        ("Shaders/Vulkan/PShaders/Fam@MainPS(GL0).shcb", ps.as_slice()),
        ("Shaders/Vulkan/VShaders/Fam@HelperVS(GL0).shcb", helper_vs.as_slice()),
        ("Shaders/Vulkan/VShaders/Fam@MainVS(GL0).shcb", main_vs.as_slice()),
    ]);
    let (pixel, ..) = pak.select_stage("Fam", Stage::Pixel, 0).unwrap().unwrap();
    let (vertex, ..) = pak
        .select_linked("Fam", Stage::Vertex, 0, pixel)
        .unwrap()
        .expect("a linkable vertex shader");
    assert_eq!(vertex.entry, "MainVS");

    let reflection = pak.reflect(pixel).unwrap();
    let inputs: Vec<u32> = reflection.inputs.iter().map(|v| v.location).collect();
    assert_eq!(inputs, vec![0, 1, 2, 5]);
    let outputs: Vec<u32> = pak.reflect(vertex).unwrap().outputs.iter().map(|v| v.location).collect();
    assert_eq!(outputs, vec![0, 1, 2, 3, 4, 5]);
    std::fs::remove_file(&path).ok();
}

#[test]
fn linked_selection_returns_none_when_nothing_links() {
    use rspirv::spirv::ExecutionModel::{Fragment, Vertex};
    let ps = shcb_with_io(Fragment, &[0, 7], &[0], 0);
    let vs = shcb_with_io(Vertex, &[], &[0, 1], 0);
    let (pak, path) = open_pak("nolink", &[
        ("Shaders/Vulkan/PShaders/Fam@MainPS(GL0).shcb", ps.as_slice()),
        ("Shaders/Vulkan/VShaders/Fam@MainVS(GL0).shcb", vs.as_slice()),
    ]);
    let (pixel, ..) = pak.select_stage("Fam", Stage::Pixel, 0).unwrap().unwrap();
    assert!(pak.select_linked("Fam", Stage::Vertex, 0, pixel).unwrap().is_none());
    std::fs::remove_file(&path).ok();
}

/// A shader source names an include with another case than the file has
/// (`#include shadeLib` for `ShadeLib.cfib`). The game's file system does not
/// see the case. An exact name still wins: `Common` and `common` are two files.
#[test]
fn a_shader_bin_is_found_with_another_case_when_only_one_name_fits() {
    let (pak, path) = open_pak("case", &[
        ("Shaders/CFXIB/Vulkan/ShadeLib.cfib", b"shade"),
        ("Shaders/CFXIB/Vulkan/Common.cfxb", b"effect"),
        ("Shaders/CFXIB/Vulkan/common.cfib", b"include"),
        ("Shaders/CFXIB/Vulkan/TwoA.cfib", b"a"),
        ("Shaders/CFXIB/Vulkan/twoa.cfxb", b"b"),
    ]);
    assert_eq!(pak.read_shader_bin("shadeLib").unwrap(), b"shade");
    assert_eq!(pak.read_shader_bin("Common").unwrap(), b"effect");
    assert_eq!(pak.read_shader_bin("common").unwrap(), b"include");
    // Two names fit and neither is exact: no guess.
    assert!(pak.read_shader_bin("TWOA").is_err());
    std::fs::remove_file(&path).ok();
}

#[test]
fn shcb_payload_is_confined_to_declared_size() {
    let mut block = shcb(7);
    block[16..20].copy_from_slice(&32u32.to_le_bytes());
    assert_eq!(starbreaker_shadercache::shcb::parse(&block).unwrap().payload, &[7; 4]);
    block[16..20].copy_from_slice(&37u32.to_le_bytes());
    assert!(starbreaker_shadercache::shcb::parse(&block).is_err());
}

#[test]
fn embedded_zip_checks_member_and_local_ranges_before_reading() {
    use starbreaker_p4k::{EmbeddedZip, P4kError};
    use std::fs::{File, OpenOptions};
    use std::io::Write;

    let name = "Shaders/CFXIB/Vulkan/Boundary.cfib";
    let zip = stored_zip(&[(name, b"test")]);
    let prefix = b"host prefix";
    let suffix = b"unrelated host bytes";
    let test_dir = std::env::var_os("PAPERCLIP_RUN_SCRATCH_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = test_dir.join(format!("starbreaker-member-bounds-{}.pak", std::process::id()));
    let mut host = OpenOptions::new().create_new(true).write(true).open(&path).unwrap();
    let base = prefix.len() as u64;
    let size = zip.len() as u64;

    // Three independent members in one host. The directory and local-table
    // boundary checks must use each member's own extent.
    let mut bad_directory = zip.clone();
    let dir_offset_field = zip.len() - 6;
    bad_directory[dir_offset_field..dir_offset_field + 4]
        .copy_from_slice(&(zip.len() as u32).to_le_bytes());
    let mut bad_local = zip.clone();
    bad_local[28..30].copy_from_slice(&64u16.to_le_bytes());

    for part in [prefix.as_slice(), &zip, &bad_directory, &bad_local, suffix.as_slice()] {
        host.write_all(part).unwrap();
    }
    drop(host);
    let archive = EmbeddedZip::open(File::open(&path).unwrap(), base, size).unwrap();
    assert_eq!(archive.read(0, 4).unwrap(), b"test");
    assert!(matches!(archive.read(0, 3), Err(P4kError::ResourceLimit(_))));
    assert!(matches!(
        EmbeddedZip::open(File::open(&path).unwrap(), base + size, size),
        Err(P4kError::ArchiveBounds(_))
    ));
    let archive = EmbeddedZip::open(File::open(&path).unwrap(), base + 2 * size, size).unwrap();
    assert!(matches!(archive.read(0, 4), Err(P4kError::ArchiveBounds(_))));
    assert!(matches!(
        EmbeddedZip::open(File::open(&path).unwrap(), u64::MAX, size),
        Err(P4kError::ArchiveBounds(_))
    ));
    assert!(EmbeddedZip::open(File::open(&path).unwrap(), base, 3).is_err());
    drop(archive);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn embedded_zip_reads_within_physical_record_order() {
    use starbreaker_p4k::{EmbeddedZip, P4kError};
    use std::fs::File;

    let mut zip = stored_zip(&[("a", b"first"), ("b", b"second")]);
    let eocd = zip.len() - 22;
    let cd = u32::from_le_bytes(zip[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
    let record_len = (eocd - cd) / 2;
    zip[cd..eocd].rotate_left(record_len);
    let scratch = std::env::var_os("PAPERCLIP_RUN_SCRATCH_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = scratch.join(format!("starbreaker-inner-records-{}.pak", std::process::id()));
    let open = |bytes: &[u8]| {
        std::fs::write(&path, bytes).unwrap();
        EmbeddedZip::open(File::open(&path).unwrap(), 0, bytes.len() as u64)
    };
    {
        let archive = open(&zip).unwrap();
        assert_eq!(archive.read(0, 6).unwrap(), b"second");
        assert_eq!(archive.read(1, 5).unwrap(), b"first");
    }
    // The first physical record has no spare space before the next header.
    zip[28..30].copy_from_slice(&1u16.to_le_bytes());
    let overlap = open(&zip).unwrap().read(1, 5);
    zip[28..30].fill(0);
    zip[cd + 42..cd + 46].fill(0);
    let duplicate = open(&zip);
    std::fs::remove_file(path).unwrap();
    assert!(matches!(overlap, Err(P4kError::ArchiveBounds(_))));
    assert!(matches!(duplicate, Err(P4kError::ArchiveBounds(_))));
}

#[test]
fn mapped_embedded_zip_respects_host_record_boundaries() {
    use starbreaker_p4k::{MappedP4k, P4kError};

    let zip = stored_zip(&[("data", b"test")]);
    let name = "inner.pak";
    let scratch = std::env::var_os("PAPERCLIP_RUN_SCRATCH_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = scratch.join(format!("starbreaker-host-bounds-{}.p4k", std::process::id()));
    for sibling in [false, true] {
        let mut members = vec![(name, zip.as_slice())];
        if sibling {
            members.push(("sibling", b"data"));
        }
        let mut host = stored_zip(&members);
        std::fs::write(&path, &host).unwrap();
        let archive = MappedP4k::open(&path).unwrap();
        assert_eq!(archive.read_file_bounded(name, zip.len(), zip.len()).unwrap(), zip);
        for (compressed, decoded, expected) in [
            (zip.len() - 1, zip.len(), "compressed entry bytes"),
            (zip.len(), zip.len() - 1, "decoded entry bytes"),
        ] {
            assert!(matches!(
                archive.read_file_bounded(name, compressed, decoded),
                Err(P4kError::ResourceLimit(section)) if section == expected
            ));
        }
        let inner = archive.open_embedded_zip(archive.entry(name).unwrap()).unwrap();
        assert_eq!(inner.read(0, 4).unwrap(), b"test");
        drop((inner, archive));

        let cd = host.len() - 6;
        let cd = u32::from_le_bytes(host[cd..cd + 4].try_into().unwrap()) as usize;
        let inconsistent_size = (zip.len() as u32 + 1).to_le_bytes();
        for offset in [18, 22, cd + 20, cd + 24] {
            host[offset..offset + 4].copy_from_slice(&inconsistent_size);
        }
        std::fs::write(&path, &host).unwrap();
        let archive = MappedP4k::open(&path).unwrap();
        let result = archive.open_embedded_zip(archive.entry(name).unwrap());
        assert!(matches!(result, Err(P4kError::ArchiveBounds(_))), "sibling: {sibling}");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn embedded_zip_checks_footer_count_and_zip64_record_size() {
    use starbreaker_p4k::{EmbeddedZip, P4kError};
    use std::fs::File;

    let zip = stored_zip(&[("one", b"first"), ("two", b"second")]);
    let eocd = zip.len() - 22;
    let mut zip64 = zip[..eocd].to_vec();
    zip64.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
    zip64.extend_from_slice(&44u64.to_le_bytes());
    zip64.extend_from_slice(&[0; 12]); // versions and disk numbers
    zip64.extend_from_slice(&3u64.to_le_bytes()); // CryEngine-style overcount
    zip64.extend_from_slice(&3u64.to_le_bytes());
    for offset in [12, 16] {
        let value = u32::from_le_bytes(zip[eocd + offset..eocd + offset + 4].try_into().unwrap());
        zip64.extend_from_slice(&u64::from(value).to_le_bytes());
    }
    zip64.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
    zip64.extend_from_slice(&0u32.to_le_bytes());
    zip64.extend_from_slice(&0u64.to_le_bytes()); // stale CryEngine locator
    zip64.extend_from_slice(&1u32.to_le_bytes());
    zip64.extend_from_slice(&zip[eocd..]);
    let count = zip64.len() - 12;
    zip64[count..count + 2].copy_from_slice(&u16::MAX.to_le_bytes());

    let scratch = std::env::var_os("PAPERCLIP_RUN_SCRATCH_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = scratch.join(format!("starbreaker-footer-bounds-{}.pak", std::process::id()));
    let open = |bytes: &[u8]| {
        std::fs::write(&path, bytes).unwrap();
        EmbeddedZip::open(File::open(&path).unwrap(), 0, bytes.len() as u64)
    };
    assert_eq!(open(&zip64).unwrap().entries().len(), 2);
    let mut low_count = zip.clone();
    low_count[eocd + 8..eocd + 12].copy_from_slice(&[1, 0, 1, 0]);
    let low_count = open(&low_count);

    zip64[eocd + 4..eocd + 12].copy_from_slice(&45u64.to_le_bytes());
    let oversized_footer = open(&zip64);
    drop(std::fs::remove_file(path));
    assert!(matches!(low_count, Err(P4kError::ArchiveBounds(_))));
    assert!(matches!(oversized_footer, Err(P4kError::ArchiveBounds(_))));
}

fn deflate(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// A ZIP with one Deflate member. `flags` sets the local and central flag words.
fn deflated_zip(name: &str, data: &[u8], flags: u16) -> Vec<u8> {
    let mut zip = stored_zip(&[(name, &deflate(data))]);
    let eocd = zip.len() - 22;
    let cd = u32::from_le_bytes(zip[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
    for (flags_at, method_at, size_at) in [(6, 8, 22), (cd + 8, cd + 10, cd + 24)] {
        zip[flags_at..flags_at + 2].copy_from_slice(&flags.to_le_bytes());
        zip[method_at..method_at + 2].copy_from_slice(&8u16.to_le_bytes());
        zip[size_at..size_at + 4].copy_from_slice(&(data.len() as u32).to_le_bytes());
    }
    zip
}

fn read_ext_pak(
    host: &[u8],
) -> Result<Vec<(String, Vec<u8>)>, starbreaker_shadercache::ShaderCacheError> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "starbreaker-compressed-pak-{}-{}.p4k",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&path, host).unwrap();
    let result = starbreaker_shadercache::read_pak_entries(&path, starbreaker_shadercache::EXT_PAK);
    std::fs::remove_file(path).unwrap();
    result
}

#[test]
fn compressed_secondary_pak_is_read_within_its_byte_budget() {
    use starbreaker_p4k::P4kError;
    use starbreaker_shadercache::{EXT_PAK, ShaderCacheError};

    let inner = stored_zip(&[("dir/", b""), ("dir/a.ext", b"first"), ("b.ext", b"second")]);
    let files = read_ext_pak(&deflated_zip(EXT_PAK, &inner, 0)).unwrap();
    assert_eq!(files, [
        (r"dir\a.ext".to_owned(), b"first".to_vec()),
        ("b.ext".to_owned(), b"second".to_vec()),
    ]);

    // The pak itself decodes past the 32 MiB budget.
    let result = read_ext_pak(&deflated_zip(EXT_PAK, &vec![0; 33 << 20], 0));
    assert!(
        matches!(result, Err(ShaderCacheError::P4k(P4kError::ResourceLimit("decoded entry bytes")))),
        "{:?}", result.map(|files| files.len())
    );

    // A small pak holds a member that decodes past the per-entry ceiling.
    let bomb = deflated_zip("a.ext", &vec![0; 17 << 20], 0);
    let result = read_ext_pak(&deflated_zip(EXT_PAK, &bomb, 0));
    assert!(
        matches!(result, Err(ShaderCacheError::P4k(P4kError::ResourceLimit("decoded entry bytes")))),
        "{:?}", result.map(|files| files.len())
    );

    // The inner local header points past the member's own record.
    let mut overlap = stored_zip(&[("a", b"first"), ("b", b"second")]);
    overlap[28..30].copy_from_slice(&1u16.to_le_bytes());
    let result = read_ext_pak(&deflated_zip(EXT_PAK, &overlap, 0));
    assert!(matches!(result, Err(ShaderCacheError::P4k(P4kError::ArchiveBounds(_)))), "{result:?}");
}

#[test]
fn encrypted_secondary_pak_checks_its_size_before_decoding() {
    use starbreaker_p4k::P4kError;
    use starbreaker_shadercache::{EXT_PAK, ShaderCacheError};

    let result = read_ext_pak(&deflated_zip(EXT_PAK, &vec![0; 33 << 20], 1));
    assert!(
        matches!(result, Err(ShaderCacheError::P4k(P4kError::ResourceLimit("decoded entry bytes")))),
        "{:?}", result.map(|files| files.len())
    );
}
