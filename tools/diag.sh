export HOME=/root LANG=C.UTF-8
to=$(grep -o '[a-z]*@localhost' /root/try.sh | head -1)
python3 /root/here.py $to 'C:\\\\there.py' ssh
f=/root/arc.exe; n=$(stat -c %s $f)
count='$i=[Console]::OpenStandardInput();$b=New-Object byte[] 65536;$n='$n';while($n -gt 0){$c=$i.Read($b,0,[Math]::Min($n,$b.Length));if($c -le 0){break};$n-=$c};"missing $n"'
for more in "" "-InputFormat None" "" "-InputFormat None" "-InputFormat None"; do
    s=$(date +%s%N)
    out=$(timeout 8 ssh -T -o BatchMode=yes -o LogLevel=ERROR $to "powershell -NoProfile -NonInteractive $more -OutputFormat Text -EncodedCommand $(printf '%s' "$count" | iconv -t UTF-16LE | base64 -w0)" < $f 2>/dev/null | tr '\r\n' '  ')
    echo "powershell $more: $out [$((($(date +%s%N) - s) / 1000000))ms]"
done
