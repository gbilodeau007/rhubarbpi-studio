"""Asks a Profinet device for its type, order number and firmware (read-only).

Usage: python3 identify.py [address]     (default: the G210, 10.0.0.200)
"""
import re, socket, struct, sys, uuid

ip = sys.argv[1] if len(sys.argv) > 1 else "10.0.0.200"
EPM = uuid.UUID("e1af8308-5d1f-11c9-91a4-08002b14a0fa").bytes_le  # DCE/RPC endpoint mapper
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(3)
body = struct.pack("<II16xI16xHHI20xI", 0, 1, 2, 0, 0, 1, 1)  # lookup, first entry
head = bytes([4, 0, 0x20, 0, 0x10, 0, 0, 0]) + bytes(16) + EPM + uuid.uuid4().bytes_le
head += struct.pack("<IIIHHHHHBB", 0, 3, 0, 2, 0xFFFF, 0xFFFF, len(body), 0, 0, 0)
s.sendto(head + body, (ip, 34964))
try:
    d = s.recv(2000)
except socket.timeout:
    sys.exit(f"{ip}: no answer")
found = [t.decode() for t in re.findall(rb"[ -~]{6,}", d[80:])]
print(f"{ip}: {found[0] if found else 'answered, without a type'}")
