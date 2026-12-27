export HOME=/root LANG=C.UTF-8
to=$(grep -o '[a-z]*@localhost' /root/try.sh | head -1)
for target in 127.0.0.1:8101 localhost:8101 '[::1]:8101' 127.0.0.1:8102 localhost:8102 '[::1]:8102' localhost:9 127.0.0.1:9 10.255.255.1:80 no-such-host:80; do
    s=$(date +%s%N)
    (printf 'GET /hello.txt HTTP/1.0\r\n\r\n'; sleep 3) | timeout 6 ssh -T -o BatchMode=yes -o LogLevel=DEBUG2 -W $target $to > /tmp/out 2> /tmp/said
    echo "== $target: $? $(tail -1 /tmp/out | tr -d '\r') $((($(date +%s%N) - s) / 1000000))ms | $(grep -a 'open confirm\|open failed' /tmp/said | tr '\r\n' '  ')"
done
