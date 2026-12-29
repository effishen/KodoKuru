set -eu
export PATH=/usr/local/bin:/usr/bin:/bin
unset PYTHONPATH PYTHONHOME BASH_ENV ENV
export PLAYWRIGHT_BROWSERS_PATH=/opt/kodokuru-screen/browsers
python=/opt/kodokuru-screen/bin/python
if [ ! -x "$python" ]; then
    python=/usr/bin/python3
    if [ -x /opt/browser/bin/python ] && [ -d /opt/pw ]; then
        python=/opt/browser/bin/python
        export PLAYWRIGHT_BROWSERS_PATH=/opt/pw
    fi
fi
# Keep this shell as the launch process. If it stops, xvfb-run can still
# close the display and remove its private files when the helper reads EOF.
/usr/bin/xvfb-run -a -s '-screen 0 1280x800x24 -noreset -dpi 96' "$python" -IBu -c "$1" "$2"
exit "$?"
