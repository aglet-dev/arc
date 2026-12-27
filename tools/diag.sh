export HOME=/root LANG=C.UTF-8
to=$(grep -o '[a-z]*@localhost' /root/try.sh | head -1)
f=/root/arc.exe; n=$(stat -c %s $f); sum=$(sha256sum $f | cut -c1-16)
cp $f /tmp/new-1.exe; tar -cf /tmp/t.tar -C /tmp new-1.exe
o="-T -o BatchMode=yes -o LogLevel=ERROR"
ps() { # NAME SCRIPT FILE
    s=$(date +%s%N)
    out=$(timeout 8 ssh $o $to "powershell -NoProfile -NonInteractive -InputFormat None -OutputFormat Text -EncodedCommand $(printf '$ProgressPreference="SilentlyContinue";%s;$(Get-FileHash $t).Hash.Substring(0,16).ToLower()' "$2" | iconv -t UTF-16LE | base64 -w0)" < $3 2>&1 | tr '\r\n' '  ')
    code=$?
    echo "$1: $([ "${out% *}" != "${out%$sum*}" ] && echo GOOD) $out [$((($(date +%s%N) - s) / 1000000))ms]" | cut -c1-300
}
echo "$n $sum"
loop() { printf '%s' '$t="$env:TEMP\\'$1'";$f=[IO.File]::Create($t);$n='$n';$b=New-Object byte[] '$2';while($n -gt 0){$c=$i.Read($b,0,[Math]::Min($n,$b.Length));if($c -le 0){break};$f.Write($b,0,$c);$n-=$c};$f.Close()'; }
ps "read 64K" '$i=[Console]::OpenStandardInput();'"$(loop a 65536)" $f
ps "read 4K" '$i=[Console]::OpenStandardInput();'"$(loop b 4096)" $f
ps "buffered" '$i=New-Object IO.BufferedStream([Console]::OpenStandardInput(65536),1048576);'"$(loop c 65536)" $f
ps "by handle" '$h=[object].Assembly.GetType("Microsoft.Win32.Win32Native").GetMethod("GetStdHandle",[Reflection.BindingFlags]"NonPublic,Static").Invoke($null,@(-10));$i=New-Object IO.FileStream((New-Object Microsoft.Win32.SafeHandles.SafeFileHandle($h,$false)),([IO.FileAccess]::Read));'"$(loop d 65536)" $f
ps "tar in it" '$t="$env:TEMP\new-1.exe";tar.exe -xf - -C $env:TEMP;"code $LASTEXITCODE"' /tmp/t.tar
ps "tar in it, again" '$t="$env:TEMP\new-1.exe";tar.exe -xf - -C $env:TEMP;"code $LASTEXITCODE"' /tmp/t.tar
ps "copy" '$i=[Console]::OpenStandardInput();$t="$env:TEMP\e";$f=[IO.File]::Create($t);$i.CopyTo($f);$f.Close()' $f
s=$(date +%s%N); timeout 8 ssh $o $to 'tar -xf - -C .' < /tmp/t.tar; echo "tar alone: $? [$((($(date +%s%N) - s) / 1000000))ms]"
s=$(date +%s%N); timeout 8 ssh $o $to 'tar -xf -' < /tmp/t.tar; echo "tar alone: $? [$((($(date +%s%N) - s) / 1000000))ms]"
s=$(date +%s%N); out=$(timeout 8 ssh $o $to 'python -c "import sys;print(len(sys.stdin.buffer.read()))"' < $f); echo "to the end: $out [$((($(date +%s%N) - s) / 1000000))ms]"
sleep 1; (cat $f; sleep 3) | (s=$(date +%s%N); timeout 8 ssh $o $to 'tar -xf - -C .' < /tmp/t.tar; echo "tar, open input: $? [$((($(date +%s%N) - s) / 1000000))ms]")
(cat /tmp/t.tar; sleep 4) | (s=$(date +%s%N); timeout 8 ssh $o $to 'tar -xf - -C .'; echo "tar, open input: $? [$((($(date +%s%N) - s) / 1000000))ms]")
