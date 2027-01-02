#!/usr/bin/env python3
# 造一个独立的 classes2.dex：只含 Lcom/zgf/demo/Extra;，
# 静态 helper()I 返回 3，extraProbe()I 调 helper 后 *2+1 得到 7。
import struct, sys

def uleb(v):
    out = bytearray()
    while True:
        b = v & 0x7f
        v >>= 7
        if v:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)

class W:
    def __init__(self):
        self.b = bytearray()
    def here(self):
        return len(self.b)
    def raw(self, x):
        self.b += x
    def u16(self, v):
        self.b += struct.pack('<H', v)
    def u32(self, v):
        self.b += struct.pack('<I', v)
    def pad4(self):
        while len(self.b) % 4:
            self.b.append(0)

strings = ["()I", "I", "Lcom/zgf/demo/Extra;", "Ljava/lang/Object;", "V", "extraProbe", "helper"]
s_index = {s: i for i, s in enumerate(strings)}
w = W()
w.raw(bytearray(0x70))

# string_ids
str_off_pos = w.here()
w.raw(bytearray(4 * len(strings)))
str_offsets = []
for s in strings:
    w.pad1 = None
    # string_data 是 MUTF-8：uleb(字节数) + UTF-8 字节 + 0x00
    body = s.encode('utf-8')
    off = w.here()
    w.raw(uleb(len(body)))
    w.raw(body)
    w.raw(b'\x00')
    str_offsets.append(off)

# type_ids：I=0, Extra=1, Object=2, V=3
w.pad4(); type_off = w.here()
types = [s_index["I"], s_index["Lcom/zgf/demo/Extra;"], s_index["Ljava/lang/Object;"], s_index["V"]]
for t in types:
    w.u32(t)

# proto_ids：()I
w.pad4(); proto_off = w.here()
w.u32(s_index["()I"]); w.u32(0); w.u32(0)  # shorty, return=I, params=0

# method_ids：helper 0, extraProbe 1
w.pad4(); method_off = w.here()
w.u16(1); w.u16(0); w.u32(s_index["helper"])
w.u16(1); w.u16(0); w.u32(s_index["extraProbe"])

# code_item：helper -> 3
w.pad4(); code_helper = w.here()
w.raw(struct.pack('<HHHHII', 1, 0, 0, 0, 0, 2))
w.raw(struct.pack('<HH', 0x0312, 0x000F))  # const/4 v0, 3 ; return v0

# code_item：extraProbe -> helper()*2+1
w.pad4(); code_probe = w.here()
body = struct.pack('<HHH', 0x0071, 0, 0x0000)      # invoke-static {}, helper()I
body += struct.pack('<H', 0x000A)                   # move-result v0
body += struct.pack('<HH', 0x00DA, 0x0002)          # mul-int/lit8 v0, v0, 2
body += struct.pack('<H', 0x1112)                   # const/4 v1, 1
body += struct.pack('<H', 0x01B0)                   # add-int/2addr v0, v1
body += struct.pack('<H', 0x000F)                   # return v0
w.raw(struct.pack('<HHHHII', 2, 0, 0, 0, 0, len(body) // 2))
w.raw(body)

# class_data：0 静态字段 0 实例字段 2 direct 0 virtual
w.pad4(); cd_off = w.here()
w.raw(uleb(0)); w.raw(uleb(0)); w.raw(uleb(2)); w.raw(uleb(0))
w.raw(uleb(0)); w.raw(uleb(0x0009)); w.raw(uleb(code_helper))
w.raw(uleb(1)); w.raw(uleb(0x0009)); w.raw(uleb(code_probe))

# class_defs：1 条
w.pad4(); class_off = w.here()
w.u32(1)          # class_idx = Extra
w.u32(0x0001)
w.u32(2)          # superclass = Object
w.u32(0)          # interfaces
w.u32(0xFFFFFFFF) # source_file = none
w.u32(0)
w.u32(cd_off)
w.u32(0)

blob = bytearray(w.b)
header = bytearray(0x70)
header[0:8] = b"dex\n035\x00"
for i, o in enumerate(str_offsets):
    struct.pack_into('<I', blob, str_off_pos + 4 * i, o)
struct.pack_into('<I', header, 32, len(blob))
struct.pack_into('<I', header, 36, 0x70)
struct.pack_into('<I', header, 40, 0x12345678)
struct.pack_into('<I', header, 56, len(strings));  struct.pack_into('<I', header, 60, str_off_pos)
struct.pack_into('<I', header, 64, len(types));    struct.pack_into('<I', header, 68, type_off)
struct.pack_into('<I', header, 72, 1);             struct.pack_into('<I', header, 76, proto_off)
struct.pack_into('<I', header, 80, 0);             struct.pack_into('<I', header, 84, 0)
struct.pack_into('<I', header, 88, 2);             struct.pack_into('<I', header, 92, method_off)
struct.pack_into('<I', header, 96, 1);             struct.pack_into('<I', header, 100, class_off)
struct.pack_into('<I', header, 104, len(blob) - 0x70); struct.pack_into('<I', header, 108, 0x70)
blob[0:0x70] = header
import hashlib
digest = hashlib.sha1(bytes(blob[32:])).digest()
blob[12:32] = digest
out = sys.argv[1] if len(sys.argv) > 1 else 'testdata/classes2.dex'
open(out, 'wb').write(bytes(blob))
print('wrote', out, len(blob), 'bytes')
