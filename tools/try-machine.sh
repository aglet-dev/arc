#!/bin/sh
# Works with a real machine, through its own ssh server and a real login. The
# tests cannot do that, since their server has no part in the logins of the
# system.
#
#   tools/try-machine.sh ARC DESTINATION
#
# The login has a program `greet` on the PATH of its shell. With
# NEEDS_LINGER=COMMAND, the machine ends everything at the end of a login, and
# COMMAND allows the user to leave something behind.
set -eu
arc=$1
destination=$2
ARC_SESSION=try-$$
export ARC_SESSION

fail() {
    echo "FAILED: $1"
    exit 1
}

# Ends every connection, as after a pause of two minutes.
log_out() {
    for socket in /tmp/arc-"$(id -u)"/*; do
        [ -S "$socket" ] && ssh -o ControlPath="$socket" -O exit "$destination" 2>/dev/null || true
    done
    sleep 2
}

if [ -n "${NEEDS_LINGER:-}" ]; then
    said=$("$arc" node add box "$destination" 2>&1) && fail "a machine that ends every job was added"
    echo "$said"
    echo "$said" | grep -q "loginctl enable-linger" || fail "it does not say what to do"
    log_out
    sh -c "$NEEDS_LINGER"
fi
"$arc" node add box "$destination"
"$arc" node doctor box
"$arc" run -n box --shell 'echo "PATH is $PATH"; ls -a'
"$arc" run -n box -- greet "a  b" '$HOME' | tee /dev/stderr | grep -qF 'hello a  b $HOME' ||
    fail "the program of the login shell was not found, or got something else"

"$arc" run -n box --detach-after 0 --shell 'sleep 6; echo finished; exit 3' && fail "it was to go on"
"$arc" start box:service -- sleep 600
log_out
sleep 4
code=0
said=$("$arc" wait box#3) || code=$?
echo "$said"
[ "$code" = 3 ] || fail "the exit code is $code"
echo "$said" | grep -q finished || fail "the output is not whole"
"$arc" status box | tee /dev/stderr | grep -q "service #4 running" || fail "the service is gone"
"$arc" stop box --all

mkdir -p try-machine && echo one > try-machine/a
"$arc" push try-machine box:pushed
"$arc" pull box:pushed/a try-machine-a
[ "$(cat try-machine-a)" = one ] || fail "the file is another one"
"$arc" node rm box
echo "all is well"
