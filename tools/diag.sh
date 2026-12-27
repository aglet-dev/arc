export HOME=/root LANG=C.UTF-8
to=$(grep -o '[a-z]*@localhost' /root/try.sh | head -1)
t() { s=$(date +%s%N); timeout 20 "$@" </dev/null; echo "[$? $((($(date +%s%N) - s) / 1000000))ms]"; }
t ssh -o BatchMode=yes $to 'echo a; uname -s; echo b'
head -c 40000000 /dev/urandom > /tmp/data
s=$(date +%s%N); timeout 20 ssh -o BatchMode=yes $to 'findstr /v x > nul' < /tmp/data; echo "[$? $((($(date +%s%N) - s) / 1000000))ms]"
timeout 45 arc node add win $to --runner-binary /root/arc.exe </dev/null > /tmp/out 2>&1 & 
for n in 1 2 3 4 5 6 7 8 9; do sleep 5; echo "+++ linux after $((n * 5))s"; ps -o pid,ppid,stat,args | cut -c1-200 | grep -v 'ps -o\|cut\|grep'; done
wait; cat /tmp/out
