# Word·Excel·한글 실측 도구

저장소 루트에서 Windows PowerShell 5.1로 빌드한다. 이 폴더는 자체 Cargo 작업공간이며 데스크톱 앱의 배포 의존성에 포함되지 않는다.

```powershell
cargo +1.93.1 build --locked --manifest-path tools/office/Cargo.toml
$office = (Resolve-Path .\tools\office\target\debug\office.exe).Path
& $office review_navigation
```

`CARGO_TARGET_DIR`을 지정했다면 그 폴더의 `debug\office.exe`를 사용한다. 아래 표와 [영역별 문서](../../docs/office/README.md)의 `office`는 PowerShell에서 `& $office`로 실행한다.

- 실측에는 Windows와 해당 앱이 필요하다. 한글은 등록된 파일 접근 확인 모듈과 함께 실행한다. 다른 한글 측정 작업과 공유하는 잠금 폴더는 기본적으로 `%TEMP%\dlt-hangul.lock`이며 `DLT_HANGUL_LOCK`으로 지정할 수 있다.
- PDF를 읽는 명령은 외부 `mutool`을 호출한다. PATH에 추가하거나 `$env:DLT_MUTOOL`에 실행 파일 절대 경로를 넣는다. 1.28.5에서 `convert -F stext`와 `draw -F trace`로 검증했다. 실행 파일은 저장소에 포함하지 않는다.
- `DIR`은 작업별로 분리한 빈 임시 폴더로 시작한다. 여러 단계로 구성된 검사는 같은 폴더를 이어 쓴다. 측정 도구는 기존 출력 파일을 덮어쓸 수 있다. `OUT`과 `FIXTURE`에는 검토용 사본을 사용한다.
- 입력 생성과 저장된 자료의 비교는 해당 명령에 한해 Linux에서도 가능하다. 실제 앱 실행과 COM 호출은 Windows에서만 컴파일된다.

## Word

| 명령 | 하는 일 |
| --- | --- |
| `office cell_format_cases DIR [NAME ...]` | 셀 선택, 음영과 테두리 38건. 예를 들어 `plain_top`만 지정할 수 있다. |
| `office merged_cell_and_break_cases DIR` | 병합 셀과 단 나누기, 링크 뒤의 치환을 확인한다. |
| `office tracked_note_and_replace_cases DIR` | 각주·미주의 문단 및 서식과 변경 추적, 링크·필드 치환을 확인한다. |
| `office preset_shape_cases DIR` | 도형 19종을 DOCX와 PDF로 내보낸다. |
| `office review_navigation` | 변경 탐색 명령 5개의 이동 순서를 확인한다. |
| `office review_selection_jobs DIR` | 고정 원자료에서 입력 58개와 변경 처리 작업 204개를 만든다. 옵션별 순서는 아래와 같다. |
| `office review_geometry DIR` | 첫 저장과 재열기 단계에 맞춰 표 격자와 구역을 비교한다. |
| `office nts_composite DIR [--compare]` | [국세청 양식 시험](../../docs/office/word-nts-composite-model.md)이 `DLT_NTS_DIR`에 쓴 파일을 Word로 내보내고 PDF를 읽는다. `--compare`는 기존 PDF를 쓴다. |

### 변경 204건을 다시 확인하는 순서

```powershell
$dir = Join-Path $env:TEMP ("review-" + [guid]::NewGuid())
& $office review_selection_jobs $dir
$env:DESIGNLLM_REVIEW_ONE = $dir
cargo +1.93.1 test -p designllm-docx --lib resolve_the_measured_changes -- --ignored --nocapture
& $office review_selection_jobs $dir --open
& $office review_selection_jobs $dir --check
& $office review_geometry $dir
& $office review_selection_jobs $dir --check-fields
```

각 단계에서 종료 코드가 0인지 확인한다. `--open`은 매번 `opened.jsonl`을 새로 쓴다. 파일을 열지 못해도 다음 작업을 계속하고 마지막에 실패를 반환한다. `--open --only G15_item0_accept,G15_item0_reject`처럼 일부만 실행한 로그로는 전체 판정을 할 수 없다.

`--check`는 목록, 남은 변경, 기준이 있는 본문 텍스트와 정규화된 XML을 대조한다. 직접 일치한 196건 외에 [저장 단계별 대조](../../docs/office/word-review-model.md)가 필요한 8건을 출력한다. 표 5건은 Word가 다시 저장하며 격자를 조정한다. `review_geometry`는 이 5건과 구역 대조군 1건을 검사한다. 필드·링크 3건은 `--check-fields`가 원본에 동일한 명령을 다시 적용하고 재저장한 본문과 비교한다. 세 검사 모두 성공해야 전체 통과다.

## 한글

| 명령 | 하는 일 |
| --- | --- |
| `office author_smoke` | `DLT_HWP_AUTHOR_OUT`을 지정해 HWP의 `author_tests`가 만든 문서 11개를 연다. |
| `office native_edits DIR` | 그림 크기와 재저장 레코드를 측정한다. `DIR hwp`는 HWP 그림과 주석을 검증한다. `DIR FIXTURE [PREFIX ...]`는 [교차 시험](../../docs/office/hangul-native-edits-model.md)의 해당 행을 대조하고 파일을 갱신한다. |
| `office floating_edits DIR` | 개체가 있는 문단의 편집을 측정한다. `office floating_edits --open FILE ...`은 기존 HWPX를 연다. |
| `office floating_objects_more specs OUT` | 입력 목록을 쓴다. `build PART DIR`은 HWPX를 만들고 `measure PART DIR OUT`은 PDF까지 측정한다. PART는 A부터 K까지며 A에 그림 P 계열이 포함된다. |
| `office paragraph_borders DIR OUT [NAME ...]` | 문단 테두리의 텍스트와 도형을 측정한다. `--build DIR [NAME ...]`은 HWPX만 생성한다. |

한글이 대량 PDF 내보내기 중 응답을 멈춘 사례가 있어 세션당 최대 24개로 나눴다. PDF의 모든 쪽을 읽은 뒤 임시 파일을 최종 결과로 교체한다.

## Excel

| 명령 | 하는 일 |
| --- | --- |
| `office financial_iteration_probe` | 수식 513개와 Excel의 계산값을 JSON으로 출력한다. |
| `office financial_reopen_probe make DIR` | 새 `input.xlsx`를 만든다. [제품 저장 예제](../../docs/office/excel-functions-part2-model.md)로 `output.xlsx`를 쓴 뒤 `office financial_reopen_probe check DIR`로 값 차이, 복구 기록과 대화상자를 확인한다. |

재열기 명령은 관측 결과를 보고하므로 종료 코드와 함께 JSON의 차이 목록을 확인한다.

## 유지보수와 검증

```powershell
cargo +1.93.1 test --locked --manifest-path tools/office/Cargo.toml
cargo +1.93.1 clippy --locked --manifest-path tools/office/Cargo.toml --all-targets -- -D warnings
cargo +1.93.1 test --locked --manifest-path tools/office/Cargo.toml --lib -- --include-ignored --test-threads=1
```

마지막 명령은 실제 Word를 실행한다. CI는 기본 시험만 실행한다. `com`은 COM 값과 호출을, `session`은 창·프로세스 소유권 확인과 종료를, `pdf`는 측정값 추출을 맡는다. Word·Excel·한글 모듈에 각 앱의 작업 순서와 비교 규칙을 뒀다. HWPX 시험과 입력 생성기는 [공유 XML 생성·관찰 코드](../../crates/formats/hwpx/tests/oracle/)를 사용한다. 명시적인 COM 형식 변환과 자원 해제로 코드량은 늘었다. 각 도구에서 세션 수명과 파일 형식 처리 코드를 따로 유지할 필요가 줄었다.

기준 커밋 `bd3c3276`의 Python 파일 16개를 명령 15개와 공통 세션 코드로 이관했다. 이 명령들은 Python을 호출하지 않는다. 기존의 다른 측정 스크립트는 유지한다. [CI 도구 4개](../ci/README.md)는 별도 작업공간에 있다.

| 검증 대상 | Windows 실측 결과 |
| --- | --- |
| Word 16.0.10417 | 원본 Python과 DOCX 107개 중 95개의 비교 대상 XML이 같았다. 12개는 [525번 각주·미주 누락](../../bugs/word-note-oracle-empty-text.md) 때문에 달랐다. 입력을 바로잡은 Python과는 107개 모두 일치했다. 도형 PDF 19개는 144 dpi 픽셀까지 같았다. |
| 변경 기록과 양식 | 입력 58개의 ZIP 항목 295개와 선택 위치를 대조했다. Word로 204개 모두 다시 열었고 거부와 오류가 없었다. 단계별 검사 204건이 통과했다. 국세청 양식 22개의 Word 측정값은 Python과 줄·좌표·글꼴 이름이 같았다. |
| 한글 11 | 떠 있는 개체 331건과 문단 테두리 57건의 새 PDF 측정값 전부가 기존 기록과 일치했다. HWP 11개, 편집 11건, 재저장과 교차 대조표 4건도 확인했다. |
| Excel 16.0.10417 | 수식과 값 513쌍이 기존 기록과 같았다. 재열기 보고서도 일치했다. 제품 저장값은 Excel과 23개 중 22개가 일치했다. A1의 `RATE(10,-100,1000)`은 제품 약 −3.35×10⁻¹¹, Excel 약 −1.96×10⁻¹⁰이었다. 새 복구 기록과 대화상자는 없었다. |

Windows에서 빌드 시간을 제외하고 셀 서식 6건을 빈 폴더에 쓰는 작업을 각 구현으로 3회씩 번갈아 실행했다. Word 시작과 종료를 포함한 중앙값은 Python 10.476초, Rust 디버그 빌드 7.418초였다. 변경 작업 204건의 입력 준비는 예열 뒤 5회 중앙값이 277 ms에서 256 ms로 줄었다. 앱 전체의 성능이나 모든 명령의 속도를 측정한 결과는 아니다.

### 실패 판정 확인

실제 Word 재열기 로그의 복사본에서 한 번에 한 항목만 바꿨다. 중복·누락 행, 구역 여백 변경, 격자 대조 대상의 굵기 변경, 분류되지 않은 본문 변경, 본문 텍스트 손실, 남은 변경의 작성자 변경에 대해 `--check`가 모두 실패했다. 원자료에 별도 텍스트가 없는 T16의 재열기 텍스트를 바꾸면 `--check-fields`에서 실패했다. 두 문서 중 첫 파일을 누락시킨 경우 `--open`이 오류와 다음 문서의 정상 결과를 모두 기록한 뒤 실패했다.

이관 당시 기본 시험은 Linux 14개가 통과했다. Windows에서는 실제 Word 시험 2개를 포함한 25개가 통과했다. 두 환경에서 Office 도구의 Clippy를 경고 없이 통과했다. 한글은 구역마다 ZIP 파일을 다시 열던 처리를 한 번의 열기로 줄인 뒤 머리말·문단·개체 사례를 다시 측정해 대조표의 SHA-256이 그대로인지 확인했다.
