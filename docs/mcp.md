# Auler MCP

한국어 · [English](#english)

## 한국어

Auler 0.2부터 같은 Windows 계정의 Claude Code와 Codex에서 기준자료를 조회하고, 변환한 값을 검증하고, 검토용 초안을 제출할 수 있습니다. 설치본은 `auler-mcp.exe`를 Auler와 같은 폴더에 설치합니다. 개발 빌드는 `cargo build --locked -p auler -p auler-mcp`로 두 실행 파일을 함께 만듭니다.

### 연결

1. Auler에서 작업공간을 연 뒤 **설정 → AI 연결**로 이동합니다. ChatGPT와 MCP 연결 카드가 표시되면 **MCP 설정 열기**를 선택합니다. 실습에서는 **예제 열기**로 만든 2027년 1학기 가상 작업공간과 저장소의 `samples/messy/`에 있는 XLSX 세 파일을 사용합니다.
2. **대상 작업공간**과 **접근할 학기**를 확인합니다. 예제에서는 일정 및 교시, 과목, 분반, 교원, 강의실을 조회할 수 있게 하고 **변환값 검증**과 **검토용 초안 등록**을 선택합니다. 수강 집단과 장비까지 대조하려면 해당 권한도 선택합니다.
3. **MCP 켜기 → 연결 테스트**를 선택합니다. Auler의 테스트는 로컬 서버 응답을 확인합니다. 클라이언트가 사용하는 구성의 확인은 아래 명령으로 진행합니다.
4. 오른쪽의 클라이언트 목록에서 **Claude Code** 또는 **Codex**를 골라 **설정 복사**를 누릅니다. 설정은 현재 연결의 식별자를 포함하므로 작업 폴더의 Git 커밋에 넣지 마세요. 연결을 해제하거나 작업공간·학기를 바꾼 뒤에는 새로 연결하고 설정을 다시 복사합니다.

**Claude Code.** 복사한 JSON을 작업 폴더에 `auler.mcp.json`으로 저장합니다. 같은 폴더에서 시작하고 `/mcp`로 `auler`와 도구 네 개를 확인합니다.

```powershell
claude --mcp-config .\auler.mcp.json --strict-mcp-config
```

**Codex.** 복사한 `[mcp_servers.auler]` TOML 표를 작업 폴더의 `.codex/config.toml`에 넣습니다. 기존 `auler` 표가 있으면 해당 표를 교체합니다. 작업 폴더를 검토하고 신뢰한 뒤 Codex를 다시 시작해 `/mcp`에서 `auler`를 확인합니다. 계정의 사용자 설정에 등록하려면 `%USERPROFILE%\.codex\config.toml`에도 같은 형식을 사용할 수 있습니다. [Claude Code MCP](https://code.claude.com/docs/en/mcp) · [Codex MCP](https://developers.openai.com/codex/mcp)

### 가상 자료 변환

`samples/messy/`의 `2027-1 개설강좌 현황.xlsx`, `강의실 현황(시설팀).xlsx`, `교수 요청 메모.xlsx`를 실습 작업 폴더에 복사합니다. 설치본 사용자는 GitHub에서 이 파일들을 받을 수 있습니다. 외부 클라이언트에 실제 학교 자료를 제공하기 전에 클라이언트의 전송 범위와 학교의 자료 처리 절차를 확인합니다. [가상 XLSX 다운로드](https://github.com/Lehwon/Auler/tree/v0.1.0/samples/messy)

다음 지시를 세 파일의 시험용 셀 값과 함께 사용합니다. 클라이언트가 XLSX를 직접 읽지 못하면 로컬 스프레드시트 도구에서 필요한 셀과 그 주소만 추출해 전달할 수 있습니다. 표시 형식 `00`을 적용한 숫자 분반은 원래 셀 주소와 표시값 `01`을 함께 제공하세요.

> `auler_get_input_schema`로 현재 학기와 변환 규격을 확인하고 `auler_get_term_data`로 허용된 기준자료를 필요한 유형만 조회해 주세요. 가상 XLSX의 행을 `auler.input.v1`로 변환하고 각 행에 파일명, 시트, 행과 열을 남겨 주세요. 병합 범위가 확인된 셀의 학수번호를 이어 쓰고 분반 `01`은 문자열로 보존해 주세요. 동명이인, 건물이 없는 호실, 불명확한 인원과 요청 문구는 미해결 항목으로 남겨 주세요. `auler_validate_input`으로 검사한 뒤 받은 `reference_revision`과 새 `request_id`를 사용해 `auler_submit_review`로 초안을 제출하고 초안 번호를 알려 주세요.

**검토함 열기**에서 요청을 선택합니다. 참조 버전, 제출된 파일·시트·셀 위치, 변환된 값을 확인한 뒤 적용할 행을 선택합니다. 자료를 바꾼 뒤에는 **현재 자료와 다시 비교**를 선택합니다. 제출 결과를 받지 못했다면 그대로 재시도해도 같은 초안 번호가 반환됩니다. 내용을 고친 제출에는 새 요청 ID를 사용합니다.

허용하지 않은 자료 유형이나 다른 학기를 조회하면 `outside_scope`가 표시됩니다. 도구 목록에는 기준자료 조회, 입력 규격 조회, 변환값 검증, 검토용 초안 등록이 표시됩니다. 시간표 확정과 초안 승인은 Auler 화면에서 진행합니다. 종료할 때 설정에서 **연결 해제**를 누릅니다.

## English

Auler 0.2 and later let Claude Code and Codex under the same Windows account read selected reference data, validate normalized input, and submit review drafts. The installer places `auler-mcp.exe` alongside Auler. For a development build, run `cargo build --locked -p auler -p auler-mcp` to build both commands.

### Connect

1. Open a workspace in Auler and choose **Settings → AI connections**. If the ChatGPT and MCP cards are visible, select **Open MCP settings**. For the walkthrough, choose **Open sample** and select the fictional 2027 first semester. The three practice workbooks are in the repository's `samples/messy/` folder.
2. Verify the **Target workspace** and **Allowed semester**. For the example, allow calendar and periods, courses, sections, instructors, and rooms. Select **Validate converted input** and **Submit review drafts**. Allow student groups or equipment if you also need to compare those records.
3. Select **Enable MCP** and **Test connection**. This tests the local server. Verify the client configuration with the steps below.
4. Select **Claude Code** or **Codex** on the right, then **Copy settings**. Keep the live connection ID out of version control. After disconnecting or switching the workspace or semester, enable MCP again and copy the fresh settings.

**Claude Code.** Save the copied JSON as `auler.mcp.json` in your working folder. Start Claude Code there and use `/mcp` to verify `auler` and its four tools.

```powershell
claude --mcp-config .\auler.mcp.json --strict-mcp-config
```

**Codex.** Paste the copied `[mcp_servers.auler]` TOML table into `.codex/config.toml` in your working folder. Replace an existing `auler` table if present. Review and trust the folder, restart Codex there, and verify `auler` using `/mcp`. `%USERPROFILE%\.codex\config.toml` accepts the same format for a user-level configuration. [Claude Code MCP](https://code.claude.com/docs/en/mcp) · [Codex MCP](https://developers.openai.com/codex/mcp)

### Convert the samples

Copy the three workbook files from `samples/messy/` into the working folder. Installer users can download them from GitHub. Before sharing school data with an external client, check its transmission settings and your school's data-handling process. [Download the fictional workbooks](https://github.com/Lehwon/Auler/tree/v0.1.0/samples/messy)

Use the following prompt with the fictional cell values. If the client cannot read XLSX directly, extract the relevant values and cell addresses locally. Include the displayed code `01` and its cell address if the cell uses the numeric format `00`.

> Use `auler_get_input_schema` for the active term and expected format. Query the authorized reference types you need with `auler_get_term_data`. Convert rows from the three sample files into `auler.input.v1`. Keep the file name, worksheet, row and column for every proposed or unresolved item. Carry forward course codes where a merged range establishes the match and preserve section code `01` as a string. Leave ambiguous instructor names, rooms without a building, unclear enrollment, and uncertain notes for review. Run `auler_validate_input`, then submit the draft with `auler_submit_review` using the returned `reference_revision` and a new `request_id`. Tell me the draft number.

Use **Open review inbox** to select the request. Verify the reference version, submitted location, and converted values before choosing rows to apply. Use **Compare with current data** if the baseline changes. Retrying an identical submission returns the same review ID. Give changed input a new request ID.

Data requests for a different semester or a disallowed category return `outside_scope`. The four tools cover format lookup, reference-data lookup, validation, and draft submission. Use the Auler interface to approve changes or finalize a timetable. Choose **Disconnect** when finished.
