#!/usr/bin/env sh
# Run heavy build, test, and lint commands under strict CPU, thread, RAM,
# and I/O limits so 16 GB RAM + SSD machines stay responsive during Servo builds.
set -eu

if [ "$#" -eq 0 ]; then
	echo "usage: $0 <command> [args...]" >&2
	exit 2
fi

PRECOMMIT_CORES="${PRECOMMIT_CORES:-3}"
PRECOMMIT_THREADS="${PRECOMMIT_THREADS:-6}"
CARGO_JOBS="${CARGO_JOBS:-2}"
RUST_TEST_THREADS="${RUST_TEST_THREADS:-$PRECOMMIT_THREADS}"
CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"

if [ "$CARGO_JOBS" -gt "$PRECOMMIT_THREADS" ]; then
	CARGO_JOBS="$PRECOMMIT_THREADS"
fi

export CARGO_BUILD_JOBS="$CARGO_JOBS"
export RUST_TEST_THREADS="$RUST_TEST_THREADS"
export RAYON_NUM_THREADS="$PRECOMMIT_THREADS"
export TOKIO_WORKER_THREADS="$PRECOMMIT_THREADS"
export OMP_NUM_THREADS="$PRECOMMIT_THREADS"
export CARGO_INCREMENTAL="$CARGO_INCREMENTAL"

if command -v taskset >/dev/null 2>&1 && command -v lscpu >/dev/null 2>&1; then
	cpulist="$(lscpu -p=CPU,CORE | grep -v '^#' | awk -F, -v mc="$PRECOMMIT_CORES" -v mt="$PRECOMMIT_THREADS" '
		!($2 in ok) && nc < mc { ok[$2] = 1; nc++ }
		($2 in ok) && nt < mt { out = (out ? out "," : "") $1; nt++ }
		END { print out }
	')"
	if [ -n "$cpulist" ]; then
		set -- taskset -c "$cpulist" "$@"
	fi
fi

if command -v nice >/dev/null 2>&1; then
	set -- nice -n 10 "$@"
fi

if command -v ionice >/dev/null 2>&1; then
	set -- ionice -c 2 -n 7 "$@"
fi

exec "$@"
