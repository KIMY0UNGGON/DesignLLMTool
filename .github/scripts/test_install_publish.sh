#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
mkdir "$scratch/repo" "$scratch/dist"
cp "$root/install.sh" "$root/Cargo.toml" "$scratch/repo/"
cd "$scratch/repo"
version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\([^"]*\)"/\1/p' Cargo.toml | tr -d '\r')"
case "$(uname -s)" in Darwin) os=macos;; Linux) os=linux;; *) exit 1;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64;; x86_64|amd64) arch=x64;; *) exit 1;; esac
name="DesignLLMTool-$version-mcp-$os-$arch"
mkdir "$scratch/dist/$name"
printf '#!/bin/sh\nexit 0\n' > "$scratch/dist/$name/DesignLLMTool"
chmod +x "$scratch/dist/$name/DesignLLMTool"
(
    cd "$scratch/dist"
    COPYFILE_DISABLE=1 tar -czf "$name.tar.gz" "$name"
    shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256"
)
export DESIGNLLM_RELEASE_URL="file://$scratch/dist"

expect_failure() {
    if bash install.sh --client print > install.log 2>&1; then
        cat install.log >&2
        exit 1
    fi
    if grep -Eq '^(Unpacked |Using )' install.log; then exit 1; fi
}

touch release
expect_failure
rm release
mkdir -p "release/$name"
touch "release/$name/keep"
expect_failure
test -f "release/$name/keep"
rm "release/$name/keep"
rmdir "release/$name"
bash install.sh --client print > install.log
grep -Fq "Unpacked $name into release/" install.log
test -x "release/$name/DesignLLMTool"

# An archive holding a symbolic link is refused, and nothing is unpacked from it.
rm -rf "release/$name"
ln -s /etc/passwd "$scratch/dist/$name/link"
(
    cd "$scratch/dist"
    COPYFILE_DISABLE=1 tar -czf "$name.tar.gz" "$name"
    shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256"
)
bash install.sh --client print > install.log 2>&1 || true
grep -Fq "holds links, special files, or paths outside" install.log
if grep -Fq "Unpacked $name" install.log; then cat install.log >&2; exit 1; fi
test ! -e "release/$name"

# macOS Bash 3.2 treats an empty array as unset under nounset. Test a standalone cargo without rustup.
mkdir -p "$scratch/bin" assets/fonts target/release
for tool in uname dirname sed tr head cat mkdir mv cp rm grep; do
    ln -s "$(command -v "$tool")" "$scratch/bin/$tool"
done
cat > "$scratch/bin/cargo" <<'MOCK'
#!/bin/sh
if command -v rustup >/dev/null; then
    [ "$1" = +1.93.1 ] || exit 1
    shift
fi
[ "$#" = 4 ] && [ "$*" = 'build --release -p designllm-application' ] || exit 1
: > target/release/DesignLLMTool
MOCK
chmod +x "$scratch/bin/cargo"
PATH="$scratch/bin" "$BASH" install.sh --build --client print > install.log
test -f "target/package/$name/DesignLLMTool"
printf '#!/bin/sh\n[ "$*" = "toolchain list" ] && echo "1.93.1 (default)"\n' > "$scratch/bin/rustup"
chmod +x "$scratch/bin/rustup"
PATH="$scratch/bin" "$BASH" install.sh --build --client print > install.log
