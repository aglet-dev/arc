export HOME=/root LANG=C.UTF-8
to=$(grep -o '[a-z]*@localhost' /root/try.sh | head -1)
python3 /root/here.py $to 'C:\\\\there.py' ssh
