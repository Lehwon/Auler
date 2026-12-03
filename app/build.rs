use std::path::PathBuf;

use slint_build::DefaultTranslationContext;

fn main() {
    // UI 테스트(app/tests/ui.rs)는 요소 검색에 Slint 디버그 정보가 필요하다.
    // 릴리스 빌드에는 넣지 않아 메모리·크기 측정에 영향을 주지 않는다.
    let debug_build = std::env::var("PROFILE").is_ok_and(|p| p == "debug");

    let config = slint_build::CompilerConfiguration::new()
        // 시스템 다크 모드와 관계없이 밝은 테마로 시작한다.
        .with_style("fluent-light".into())
        // 번역 파일: i18n/<언어>/LC_MESSAGES/auler.po. 원문(msgid)은 영어다.
        .with_bundled_translations("../i18n")
        // 컴포넌트 이름을 번역 문맥으로 쓰지 않는다. 같은 문구는 한 번만 번역한다.
        .with_default_translation_context(DefaultTranslationContext::None)
        .with_debug_info(debug_build);
    slint_build::compile_with_config("ui/main.slint", config).expect("Slint UI 컴파일 실패");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        embed_windows_icon();
    }
}

/// `packaging/auler.ico`를 Win32 `.res`(RT_ICON + RT_GROUP_ICON)로 변환해
/// `auler.exe`에 직접 링크한다(추가 빌드 의존성 없음).
fn embed_windows_icon() {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;

    println!("cargo:rerun-if-changed=packaging/auler.ico");
    let ico = std::fs::read("packaging/auler.ico").expect("packaging/auler.ico 읽기 실패");
    assert!(ico.len() >= 6, "packaging/auler.ico 헤더가 너무 짧음");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let icon_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    assert!(
        reserved == 0 && icon_type == 1 && count > 0,
        "packaging/auler.ico 형식이 올바르지 않음"
    );
    let dir_end = 6 + usize::from(count) * 16;
    assert!(ico.len() >= dir_end, "packaging/auler.ico 디렉터리가 잘림");

    let mut res = Vec::with_capacity(ico.len() + 512);
    // Win32 32비트 .res 파일 시작부의 32바이트 빈 리소스 헤더
    write_res_entry(&mut res, 0, 0, 0, 0, &[]);

    let mut group = Vec::with_capacity(6 + usize::from(count) * 14);
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&count.to_le_bytes());

    for index in 0..count {
        let entry_offset = 6 + usize::from(index) * 16;
        let entry = &ico[entry_offset..entry_offset + 16];
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let image = ico
            .get(offset..offset + size)
            .expect("packaging/auler.ico 프레임 범위 오류");
        let resource_id = index + 1;
        write_res_entry(&mut res, RT_ICON, resource_id, 0x1010, 0, image);
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&resource_id.to_le_bytes());
    }
    write_res_entry(&mut res, RT_GROUP_ICON, 1, 0x1030, 0, &group);

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR 없음"));
    let res_path = out_dir.join("auler-icon.res");
    std::fs::write(&res_path, res).expect("auler-icon.res 쓰기 실패");
    println!("cargo:rustc-link-arg-bin=auler={}", res_path.display());
}

fn write_res_entry(
    out: &mut Vec<u8>,
    type_id: u16,
    name_id: u16,
    memory_flags: u16,
    language_id: u16,
    data: &[u8],
) {
    let data_size = u32::try_from(data.len()).expect("리소스 크기 초과");
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&memory_flags.to_le_bytes());
    out.extend_from_slice(&language_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}
