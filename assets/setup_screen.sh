#!/bin/bash
# Run as root inside the workspace VM, including on first boot.
set -eu
cd /
umask 022
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends python3-venv python3-pil xvfb xauth xdotool openbox xterm tesseract-ocr tesseract-ocr-eng fonts-liberation
prefix=/opt/kodokuru-screen
python3 -Im venv "$prefix"
"$prefix/bin/python" -Im pip install --disable-pip-version-check 'playwright==1.66.1'
export PLAYWRIGHT_BROWSERS_PATH="$prefix/browsers"
"$prefix/bin/python" -Im playwright install --with-deps firefox
