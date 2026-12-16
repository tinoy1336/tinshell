#!/usr/bin/env bash
# Run script tests and Python unit tests in isolated temporary directories.
set -euo pipefail

dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"

bash "$dir/test_scripts.sh"
export PYTHONDONTWRITEBYTECODE=1
python3 -m unittest discover -s "$dir" -p 'test_*.py' -v
printf 'scripts-tests: all suites passed\n'
