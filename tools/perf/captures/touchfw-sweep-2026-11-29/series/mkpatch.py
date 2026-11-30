import struct,sys
sys.path.insert(0, sys.argv[3])
import cstimg
src,out=sys.argv[1],sys.argv[2]
d=bytearray(cstimg.load(src))
for off,old,new in ((0x0f70,b"\x09\xd0",b"\x09\xe0"),(0x0f8a,b"\x0b\xd2",b"\x0b\xe0")):
    assert bytes(d[off:off+2])==old,(hex(off),d[off:off+2])
    d[off:off+2]=new
struct.pack_into("<I",d,0x1DFC,cstimg.checksum(d))
open(out,"xb").write(d)
print("checksum 0x%08x"%cstimg.checksum(d))
