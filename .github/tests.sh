#!/usr/bin/env bash
# Builds the tests on Linux (`build`) and runs them on Windows (`run`).
set -euo pipefail

build() {
	cargo xwin test --target x86_64-pc-windows-msvc --workspace --all-targets \
		--features lapis/devtools --no-run --message-format json-render-diagnostics > messages.json
	mkdir tests
	pwd > tests/root
	# Each program with the directory of its crate, where Cargo would run it.
	jq -r 'select(.profile.test and .executable) | [.executable, .manifest_path] | @tsv' messages.json |
		while IFS=$'\t' read -r program manifest; do
			cp "$program" tests/
			crate=$(dirname "$manifest")
			printf '%s\t%s\n' "$(basename "$program")" "${crate#"$PWD"/}" >> tests/list
		done
	tar -I 'zstd -T0' -cf tests.tar.zst tests
}

run() {
	tar -I zstd -xf tests.tar.zst
	here=$PWD
	# The tests contain paths like /home/runner/work/…, which Windows looks for on
	# the current drive.
	root=$(cat tests/root)
	link=$(cygpath -w "${here:0:2}$root")
	mkdir -p "$(dirname "${here:0:2}$root")"
	MSYS_NO_PATHCONV=1 cmd /c mklink /J "$link" "$(cygpath -w "$here")"
	# The default is on the system drive, which is several times slower.
	TMP=$(cygpath -w "$RUNNER_TEMP")
	export TMP TEMP=$TMP
	# Needed to shuffle the tests.
	export RUSTC_BOOTSTRAP=1

	failed=()
	while IFS=$'\t' read -r program crate; do
		echo "::group::$program"
		cd "$here/$crate"
		# Random order, to find tests that depend on each other; the seed is in the
		# log.
		"$here/tests/$program" -Zunstable-options --shuffle || failed+=("$program")
		echo '::endgroup::'
	done < "$here/tests/list"
	if ((${#failed[@]})); then
		printf '::error::Failed: %s\n' "${failed[@]}"
		exit 1
	fi
}

"$1"
