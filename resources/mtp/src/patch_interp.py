import struct, sys
src, dst, interp = sys.argv[1], sys.argv[2], sys.argv[3].encode() + b"\0"
d = bytearray(open(src, "rb").read())
e_phoff = struct.unpack_from("<Q", d, 32)[0]
e_phentsize = struct.unpack_from("<H", d, 54)[0]
e_phnum = struct.unpack_from("<H", d, 56)[0]
done = False
for i in range(e_phnum):
    off = e_phoff + i * e_phentsize
    p_type = struct.unpack_from("<I", d, off)[0]
    if p_type != 3:
        continue
    p_offset = struct.unpack_from("<Q", d, off + 8)[0]
    p_filesz = struct.unpack_from("<Q", d, off + 32)[0]
    old = bytes(d[p_offset:p_offset + p_filesz])
    print("old interp:", old, "size", p_filesz)
    if len(interp) <= p_filesz:
        d[p_offset:p_offset + p_filesz] = interp + b"\0" * (p_filesz - len(interp))
    else:
        new_off = len(d)
        d.extend(interp)
        struct.pack_into("<Q", d, off + 8, new_off)
        struct.pack_into("<Q", d, off + 32, len(interp))
    done = True
    break
if not done:
    raise SystemExit("no PT_INTERP")
open(dst, "wb").write(d)
print("wrote", dst)
