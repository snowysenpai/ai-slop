#!/usr/bin/env bash
# Dump the known Uniwill EC registers through the driver's read-only debugfs file.
# Works with Secure Boot lockdown enabled. Usage: sudo ./ec-peek.sh
set -euo pipefail

F=/sys/kernel/debug/monster_abra/ec_regs
[ "$(id -u)" -eq 0 ] || { echo "run with sudo"; exit 1; }
[ -r "$F" ] || { echo "$F not found (driver loaded? debugfs mounted?)"; exit 1; }

echo "addr    hex   76543210  register"
cat "$F"
