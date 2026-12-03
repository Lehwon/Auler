# Auler 사용 안내 / Auler user guide

[한국어](#한국어) · [English](#english)

## 한국어

### 작업공간 시작

시작 메뉴에서 Auler를 열고 **AI 없이 시작하기**를 선택합니다. **예제 학과 열기 → 예제 열기**에서 가상 학과를 먼저 살펴볼 수 있습니다. 실제 학기를 만들려면 **새 작업공간**에 학과명, 학년도·학기, 수업 요일과 교시표를 입력합니다. **작업공간 파일 만들기…**에서 폴더와 이름을 정하면 새 `.auler` 파일에 기준자료, 편성 조건, 초안과 확정본이 저장됩니다. 기존 파일은 **기존 작업공간 열기**로 엽니다. 창 상단에서 학기와 화면 언어를 전환할 수 있습니다.

### 기준자료와 편성 조건

1. 설치 폴더의 `templates/auler-standard-v1.ko.xlsx`를 복사해 작성합니다. **기준자료 → 가져오기 → XLSX 파일 선택**에서 파일을 고릅니다. 앱에서도 **표준 양식 저장**으로 같은 양식을 받을 수 있습니다. `01` 같은 분반 번호는 Excel에서 텍스트로 입력합니다.
2. 파일과 대상 학기를 확인하고 **결과 검토**에서 원본 셀, 변환값, 오류 목록을 비교합니다. 필요한 행만 선택해 **선택 항목 적용**을 누릅니다. 이름이나 호실이 모호하면 검토함에서 근거를 확인하고 자료를 바로잡습니다. 수정한 파일은 해당 초안의 **수정한 파일 불러오기**에서 다시 비교할 수 있습니다.
3. **편성 조건**에서 대상과 적용 기간을 확인하고 필수 조건과 선호 조건을 구분합니다. 현재 시간 범위는 목록과 격자에서 확인할 수 있습니다. **확인 대기** 요청은 내용을 검토하고 조건을 확정한 뒤 편성에 사용합니다.

공용 강의실은 **강의실·장비**에서 현재 학기를 확인한 뒤 그 학기의 외부 일정 확인일을 입력합니다. 학기를 복사하면 새 학기 일정을 다시 확인합니다. **과목·분반 → 편집**에서는 교시 분할(예: `2+1`) 아래 회차별 교원·강의실 유형·장비를 입력할 수 있습니다. 빈 항목은 분반 기본값을 사용하고, 교원이나 장비에 `[]`를 적으면 해당 회차의 목록을 비웁니다.

### 배치, 검증과 확정

홈의 **주간 미배정 수업(회)**은 매주 배치할 수업 회차를 셉니다. 한 분반이 `2+1`로 나뉘면 전체 수업 2회에 해당합니다.

1. **시간표**에서 미배정 수업 회차나 배치된 수업 카드 하나를 선택합니다. 시간과 강의실을 선택하거나 카드를 끈 뒤 **배치 적용**으로 초안에 반영합니다. 격자에서 마우스 없이 작업할 때는 `Tab`으로 수업 회차나 배치 작업을 열고 상세에서 요일·교시·강의실을 선택합니다. 오른쪽 상세에 후보별 장비·정원과 충돌 사유가 표시됩니다.
2. 고정할 배치는 **잠금**을 켭니다. **자동 편성** 또는 **재편성**에서 범위를 고르고 **편성 실행**을 누릅니다. 결과에서 이동, 미배정과 잠금 유지 여부를 비교한 뒤 필요한 경우 **초안에 적용**합니다. 실행 중 취소하면 계산 중인 결과를 버리고 기존 초안을 사용합니다.
3. 가져오기나 AI가 만든 초안은 **검토함**에서 열고 적용할 행을 확인합니다. **검증·확정**에서 필수 충돌과 필수 미배정을 해결합니다. 안내된 선호 위반을 확인하고 확정하면 저장된 버전이 생깁니다. 이후 변경은 해당 확정본에서 수정 초안을 만들어 진행합니다.

### 출력과 백업

**출력·인계 → 시간표 출력**에서 확정 버전, PDF 또는 Excel, 보기 대상, 표시 항목을 선택합니다. PDF에서 **미리보기 만들기**로 쪽을 확인한 뒤 파일을 저장합니다. 학교 CSV는 **학교 제출**에서 양식 JSON과 확정 버전을 고른 뒤 저장합니다. `templates/school-submission-example.json`으로 열 순서, 요일·교시 코드와 UTF-8 또는 CP949 설정을 실습할 수 있습니다. **인수인계**에서는 전달할 조건을 선택해 같은 버전의 JSON을 저장합니다.

**백업·복원**에서 학기와 확정본을 포함하는 작업공간 사본을 `.auler-backup`으로 저장합니다. 복원은 새 `.auler` 경로에서 진행합니다. 무결성과 표시된 자료 건수를 확인하고 복원본을 열 수 있습니다. 연구실 PC 교체나 앱 업데이트 전에는 복원에 사용할 백업 파일 위치를 확인하세요.

### AI 연결

**설정 → AI 연결**에서 **Continue with ChatGPT**를 누르고 브라우저에서 계정 연결과 요금제 사용 여부를 선택합니다. 모델을 선택한 후 **ChatGPT 연결 테스트**를 누르면 짧은 예제 요청을 보냅니다. **사용량 관리**에서 계정의 사용량을 확인할 수 있습니다. 시간표 편성·저장·출력은 오프라인에서도 사용할 수 있습니다.

상단 툴바의 스파크 아이콘으로 **AI 도우미**를 엽니다. 일반 대화에서 파일·사진을 첨부하고 **보내기**를 누릅니다. 시간표에서 **선택 수업 포함**을 켜면 해당 과목·분반·회차·배치 시간·강의실도 전달합니다. **대안 배치 제안**을 고르면 **작업 자료 확인**이 표시됩니다. 현재 배치와 앱이 검증한 후보를 확인하고 전송합니다. **새 작업공간**에서 새 `.auler` 파일을 만들고 **작업공간 변경**에서 기존 파일을 엽니다. 대화와 작성 중인 메시지는 작업공간마다 따로 관리합니다.

대화로 시간표나 편성 조건을 만들어 달라고 요청하면 AI가 현재 학기의 요일과 교시표를 사용해 검토 초안을 만듭니다. 답변 아래 **검토 초안 열기**에서 교과목, 분반, 배치, 조건을 확인한 뒤 **선택 항목 적용**으로 작업공간에 반영합니다.

엑셀 변환이나 시간표 작업 템플릿을 골랐다면 **작업 자료 확인**에서 시트·범위와 항목, 가명으로 바꾼 값 또는 사용할 확정 버전을 확인한 뒤 전송할 수 있습니다. 자료 변경 제안은 **검토함**에서 승인하고, 안내문은 읽고 고친 뒤 복사하거나 텍스트 파일로 저장합니다.

**AI 도우미 → 설정**에서 **이 작업공간에 AI 기록 보관**을 켜면 최근 대화와 작업 결과가 작업공간 파일에 저장됩니다. 끄면 저장한 AI 기록이 지워집니다. 검토함에 남긴 초안과 이전에 저장한 백업은 각 파일에 보존됩니다. 연결 자격 증명은 Windows 자격 증명 관리자에 저장됩니다.

Claude Code와 Codex 연결은 설치 폴더의 `MCP.md`를 따릅니다. 실습용 자료는 저장소의 `samples/reference.json`, `samples/stress.json`과 `samples/messy/`에서 찾을 수 있습니다. 실제 자료를 연결하기 전 대상 학기와 조회·검증·초안 제출 권한을 확인하세요.

## English

### Start a workspace

Open Auler from the Start menu and choose **Start without AI**. **Open sample** opens a fictional department for practice. For your own semester, choose **New workspace** and set the department, academic year, semester, teaching days, and periods. Select **Create workspace file…** and choose a folder and name. The new `.auler` file holds reference data, constraints, drafts, and final versions. Use **Open existing workspace** to reopen a saved file. Switch semesters or interface languages in the top bar.

### Enter and review data

1. Fill a copy of `templates/auler-standard-v1.en.xlsx` from the installation folder. Choose **Data → Import → Choose XLSX file**. **Save standard template** also exports a copy. Enter section identifiers such as `01` as text in Excel.
2. Verify the file and semester, then choose **Review values**. Compare the source cells, converted values, and diagnostics. Select the rows you need and choose **Apply selected**. Investigate ambiguous names or rooms in **Review**. Use **Load corrected workbook** to compare a revised source with a saved spreadsheet draft.
3. In **Constraints**, verify the target and date range and choose the appropriate strength. The list and grid show the same time constraints. Confirm a pending request when its details are ready to use for scheduling.

For a shared room, record the external schedule check date for the active term in **Rooms & equipment**. Confirm the new semester after copying a term. In the section editor, each weekly meeting can override the default instructors, room type and equipment. Leave a field blank to inherit the section setting. Enter `[]` to clear the instructors or equipment for one meeting.

### Schedule and finalize

The home screen counts unassigned weekly meetings. A section with a 2+1 split counts as two meetings.

1. In **Timetable**, select an unassigned weekly meeting or a scheduled card. Pick a time and room or drag the card, then choose **Apply placement**. For a keyboard workflow, use `Tab` to reach the meeting and the placement actions. Choose the day, period, and room in the details panel. Check the capacity, equipment, and collision explanations.
2. Lock placements you want to keep. Choose **Auto schedule** or **Reschedule**, set the scope, and select **Run scheduling**. Compare moves, unassigned meetings, and preserved locks before choosing **Apply to draft**. Cancelling a running solver keeps the previous draft.
3. Check imports and AI changes in **Review**. Open **Validate & finalize**, resolve required conflicts and unassigned meetings, and acknowledge any remaining preference warnings. Saving creates a final version. Open a correction draft for subsequent edits.

### Export and restore

In **Export & Handover → Timetable export**, select a final version, PDF or Excel, view target, and display fields. Use **Generate preview** to inspect the PDF pages and save the file when ready. For **School submission**, select a saved version and a profile, then save the CSV. `templates/school-submission-example.json` shows column order, day and period mappings, and UTF-8 or CP949 settings. **Handover** exports the selected version and approved conditions as JSON.

In **Backup & Restore**, save a complete `.auler-backup` copy containing semesters and final versions. Restore to a new `.auler` path, verify the reported counts, and choose whether to open the copy. Confirm the backup location before changing PCs or updating the app.

### Connect AI services

Under **Settings → AI connections**, choose **Continue with ChatGPT**, then confirm the account and plan-usage choices in your browser. After choosing a model, **Test ChatGPT** sends a short sample request. **Manage usage** opens the account's usage page. Scheduling, saving, and exporting work offline.

Open **AI assistant** with the spark icon in the top bar. Use **Attach** and **Send** for general chat. On the timetable, **Include selected meeting** adds that course, section, meeting, scheduled time and room. Choosing the alternatives template leads to **Preview task data**, where you can inspect the current placement and locally verified candidates before sending. Use **New workspace** to create a `.auler` file or **Change workspace** to open another file. Each workspace has its own conversation and unsent draft.

When you ask the assistant to create a timetable or scheduling constraints, it uses the current semester's teaching days and periods to prepare a review draft. Choose **Open review draft** below the reply to check the proposed courses, sections, placements, and constraints. Use **Apply selected** to add them to the workspace.

For workbook conversion and timetable tasks, choose a template and then **Preview task data** to check the worksheet, cell range, fields, aliases, or final version before sending. Review proposed data changes in **Review**. Read and edit notice or handover text before copying or saving it.

In **AI assistant → Settings**, turn on **Keep AI history in this workspace** to save recent conversations and task results in the workspace file. Turning it off clears the saved AI history. Review drafts and earlier backups retain their contents. Windows Credential Manager stores the connection credentials.

Use `MCP.md` in the installation folder for Claude Code and Codex examples. Practice with `samples/reference.json`, `samples/stress.json`, or `samples/messy/` in the repository. Confirm the semester and the permitted data, validation, and draft submission options when connecting a client.
