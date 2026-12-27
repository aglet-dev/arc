export HOME=/root LANG=C.UTF-8
to=$(grep -o '[a-z]*@localhost' /root/try.sh | head -1)
f=/root/arc.exe; n=$(stat -c %s $f)
enc() { printf '%s' "$1" | iconv -t UTF-16LE | base64 -w0; }
count='$i=[Console]::OpenStandardInput();$b=New-Object byte[] 65536;$n='$n';$t=[Diagnostics.Stopwatch]::StartNew();while($n -gt 0){$c=$i.Read($b,0,[Math]::Min($n,$b.Length));if($c -le 0){break};$n-=$c};"missing $n after $($t.ElapsedMilliseconds)"'
ps="powershell -NoProfile -NonInteractive -OutputFormat Text -EncodedCommand $(enc "$count")"
t() { name=$1; shift; s=$(date +%s%N); out=$("$@" 2>&1 | tr '\r\n' '  '); echo "$name: $out [$((($(date +%s%N) - s) / 1000000))ms]"; }
o="-T -o BatchMode=yes -o LogLevel=ERROR"
file() { timeout 12 ssh $o "$@" $to "$ps" < $f; }
pipe() { cat $f | timeout 12 ssh $o "$@" $to "$ps"; }
echo "$n bytes"; ssh -V
t "file" file
t "pipe" pipe
t "file, compressed" file -o Compression=yes
t "pipe, compressed" pipe -o Compression=yes
t "pipe, alive" pipe -o ServerAliveInterval=5 -o ServerAliveCountMax=3
t "pipe, aes" pipe -c aes128-ctr
head -c $n /dev/urandom > /tmp/r; f=/tmp/r
t "random, compressed" pipe -o Compression=yes
head -c $n /dev/zero > /tmp/r
t "zeros, compressed" pipe -o Compression=yes
f=/root/arc.exe
t "pipe, compressed again" pipe -o Compression=yes
t "pipe again" pipe
