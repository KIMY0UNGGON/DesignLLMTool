# 배포 검증 도구

이 폴더는 자체 `Cargo.lock`을 사용하는 Rust 작업공간이다. 도구의 의존성이 배포 앱의 의존성 목록에 섞이지 않도록 분리했다. 저장소 루트에서 실행한다.

```sh
cargo +1.93.1 build --manifest-path tools/ci/Cargo.toml --locked --release --bins
cargo +1.93.1 test --manifest-path tools/ci/Cargo.toml --locked --release
```

실행 파일은 기본적으로 `tools/ci/target/release/`에 생긴다. Windows에서 별도 빌드 폴더를 쓰면 `setup_test.ps1 -Phase probe`에 `-McpProbe`로 실행 파일 경로를 넘긴다.

| 명령 | 검사 내용 |
| --- | --- |
| `mcp_probe EXE WORKSPACE [IMAGE.png]` | 임시 작업공간에서 MCP를 초기화하고 가이드와 작업공간을 조회한다. 캔버스를 만든 뒤 같은 버전의 첫 페이지가 PNG로 렌더링되는지 확인한다. |
| `gather_unix_license_texts REGISTRY_SRC INDEX_JSON OUT DEPS...` | 여러 대상의 의존성 중 색인에 없는 항목을 Cargo 레지스트리에서 찾아 새 폴더에 모은다. |
| `package_notices --texts DIR [--extra-texts DIR]... --deps FILE --template FILE --platform NAME --out DIR [--strict]` | 한 플랫폼의 의존성별 라이선스 파일을 크기와 SHA-256으로 확인하고 고지 목록을 쓴다. CI에서는 누락 시 실패하도록 `--strict`를 사용한다. |
| `check_package_notices PACKAGE.tar.gz` | 아카이브를 임시 폴더에 풀고 고지 목록의 로컬 경로와 색인의 해시를 검사한다. |

`DEPS`는 `cargo +1.93.1 tree --locked --offline -p designllm-application --target <대상> -e normal --prefix none -f '{p}|{l}'`의 출력이다. [실행 예시](../../bugs/unix-accessibility-license-index.md)와 [워크플로](../../.github/workflows/build.yml)에 입력 경로가 있다.

수집 도구는 원격 저장소에 접속하지 않는다. 수동 검토한 파일을 보존하려면 새 폴더에서 수집하고 차이를 검토한다. `NESTED`와 `METADATA ONLY`가 나오면 [원문 확인 절차](../../bugs/unix-package-notices.md)에 따라 배포된 버전의 원문과 출처를 대조한다. `CRATE-METADATA.txt`만 있는 항목도 색인에는 파일이 있는 것으로 집계된다.

## 이관 검증

기준 커밋 `bd3c3276`의 Python 구현과 비교했다. Linux와 macOS의 x64, arm64 의존성 그래프 4개에서 생성 파일 전체와 패키징 종료 코드가 같았다. [524번](../../bugs/unix-accessibility-license-index.md) 수정 전에는 두 구현 모두 누락을 보고하고 실패했다. 검증된 원문 111개를 보충한 뒤 네 대상 모두 두 구현의 엄격 검사와 아카이브 검사를 통과했다.

별도 비교 시험 58건의 성공·실패 판정도 일치했다. 아카이브 16건에는 링크, 경로 이탈, 해시 불일치와 손상된 압축 파일을 넣었다. 고지 생성 18건에는 중복 색인, 버전 불일치와 누락 경고·오류를 넣었다. 임시 MCP 서버 12건에서는 응답 누락, 잘못된 JSON, PNG 오류와 종료 실패를 확인했다. 수집 12건에서는 미리 만든 빈 출력 폴더를 사용해 파일이 없는 크레이트, 잘못된 메타데이터와 하위 폴더의 라이선스 경로를 확인했다. 수집 대상이 0개일 때 Rust 도구는 출력 폴더가 없어도 폴더와 빈 색인을 만든다.

Windows 0.1.9 배포본에 두 MCP 도구를 실행했다. 가이드 1,423자, 첫 버전 0, PNG 10,589바이트가 같았고 PNG의 SHA-256도 일치했다. 공백이 있는 임시 경로에서 `setup_test.ps1`의 `probe`와 `stop` 단계도 실행했다.

WSL의 로컬 임시 폴더에서 각 명령을 한 번 예열하고 7회 실행한 중앙값이다. 실행 파일을 미리 빌드했으므로 첫 컴파일과 다운로드 시간은 제외했다. CI 전체 소요 시간은 별도 측정이 필요하다.

| 대상 | Python | Rust 1.93.1 release |
| --- | ---: | ---: |
| 수집, 4개 그래프, 144개 크레이트 | 157.4 ms | 56.5 ms |
| 고지 생성, linux-x64 | 138.4 ms | 56.5 ms |
| 고지와 글꼴 라이선스를 담은 linux-x64 검사용 아카이브 | 406.5 ms | 263.1 ms |
