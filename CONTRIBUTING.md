# Auler 기여 안내 / Contributing to Auler

## 개발 환경 / Development environment

Windows 11 x64, Rust stable, Visual Studio Build Tools의 C++ 워크로드와 Windows SDK를 사용합니다. / Use Windows 11 x64, stable Rust, the Visual Studio C++ build tools, and a Windows SDK.

```powershell
cargo run --locked -p auler
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

## 자료와 화면 / Fixtures and UI

`samples/reference.json`은 42분반의 가상 기준 학과, `samples/stress.json`은 150분반의 스트레스 자료입니다. `samples/messy/`에는 비표준 XLSX와 예상 변환 JSON이 있습니다. 생성 코드를 고친 뒤 `cargo run --locked -p auler-samples`로 가상 자료와 `templates/`를 다시 만듭니다. 새 UI 문구는 Slint의 `@tr`과 `i18n/ko/LC_MESSAGES/auler.po`에 반영합니다. UI 테스트는 `target/tmp/ui-snapshots`에 두 언어 화면을 저장합니다. 이슈나 PR에는 가상 자료를 사용하고 Windows 버전, 재현 동작, 실제·예상 결과를 적습니다.

`samples/reference.json` is a fictional 42-section department, and `samples/stress.json` has 150 sections. `samples/messy/` contains nonstandard workbooks and the expected converted JSON. Run `cargo run --locked -p auler-samples` after changing the generators. Add new UI text through Slint `@tr` and `i18n/ko/LC_MESSAGES/auler.po`. The UI tests save both languages under `target/tmp/ui-snapshots`. Use fictional data in issues and pull requests and give the Windows version, reproduction steps, actual result, and expected result.

## 변경 제출 / Submit a change

작은 변경 단위와 실행한 검사 결과를 제출합니다. 커밋 제목은 `feat: 편성 필터 추가`처럼 유형과 한국어 설명을 씁니다. 의존성이 바뀌면 `./tools/update-third-party.ps1`로 구성 요소 목록을 갱신합니다. 현재 Windows 빌드, 두 언어 화면과 설치 검증 방법은 안내 문서를 참고하세요. [설치와 패키징](docs/install.md) · [업무 성능 측정](docs/perf/2026-11-25-release-workflow.md)

Submit a focused change with the checks you ran. Use a type and Korean description in the commit subject, such as `fixed: 내보내기 오류 수정`. Regenerate `THIRD-PARTY.md` with `./tools/update-third-party.ps1` when dependencies change. See the install guide and performance report for packaging and repeatable Windows measurements. [Install and package](docs/install.md) · [Workflow measurements](docs/perf/2026-11-25-release-workflow.md)
