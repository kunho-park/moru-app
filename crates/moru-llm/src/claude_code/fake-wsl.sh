#!/bin/sh
# Plays `wsl.exe` as far as moru uses it: runs a program with other paths.
[ "$1" = --exec ] || exit 9
shift
if [ "$1" = wslpath ]; then
	for last in "$@"; do :; done
	printf '%s\n' "$last"
	exit
fi
[ "$1" = kill ] && printf '%s\n' "$*" >"${0%/*}/killed"
exec "$@"
