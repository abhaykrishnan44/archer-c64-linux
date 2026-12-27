# SPDX-License-Identifier: GPL-2.0-only
import hashlib,socket,struct,sys,time,urllib.request as u
mode,flash,logfile=sys.argv[1:]
want=hashlib.sha256(open(flash,'rb').read()).hexdigest()
def get(p,t=30): return u.urlopen('http://127.0.0.1:8080'+p,timeout=t).read()
def wait(n=60):
    for i in range(n):
        try: return get('/',8).decode()
        except Exception as e: err=e; time.sleep(1)
    sys.exit('no answer: %r'%err)
def http():
    page=wait(); print('page:',page)
    print('page shows the right SHA-256:',want in page)
    def load():
        t=time.time(); d=get('/flash.bin')
        print('download',len(d),'identical:',hashlib.sha256(d).hexdigest()==want,'%.1fs'%(time.time()-t))
    load()
    for q in ('POST / HTTP/1.0\r\n\r\n','GET /../dev/mtd0 HTTP/1.0\r\n\r\n','GET /'+'A'*3000):
        s=socket.create_connection(('127.0.0.1',8080),timeout=20); s.sendall(q.encode())
        try: print(q[:18].split('\r')[0],'->',s.recv(60).split(b'\r')[0])
        except OSError as e: print(q[:18],'->',e)
        s.close()
    a=get('/log.txt'); print('method A log bytes',len(a))
    time.sleep(25); print('alive after 25 s idle:',want in get('/').decode())
    print(get('/method-b').decode().strip()); time.sleep(6)
    page=wait(); print('method B page:','method B' in page, want in page); load()
    b=get('/log.txt'); print('method B log bytes',len(b)); open(logfile,'wb').write(b)
def dhcp():
    s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); s.bind(('127.0.0.1',7002)); s.settimeout(1)
    mac=bytes.fromhex('020000000099'); xid=b'\x12\x34\x56\x78'
    def csum(b):
        t=sum(struct.unpack('!%dH'%(len(b)//2),b)); t=(t&0xffff)+(t>>16); return ~((t&0xffff)+(t>>16))&0xffff
    def send(opts):
        b=struct.pack('!BBBB4sHH',1,1,6,0,xid,0,0x8000)+bytes(16)+mac+bytes(202)+bytes((99,130,83,99))+opts+b'\xff'
        b+=bytes(max(0,300-len(b)))
        udp=struct.pack('!HHHH',68,67,8+len(b),0)+b
        ip=struct.pack('!BBHHHBBH4s4s',0x45,0,20+len(udp),1,0,64,17,0,bytes(4),b'\xff'*4)
        ip=ip[:10]+struct.pack('!H',csum(ip))+ip[12:]
        s.sendto(b'\xff'*6+mac+b'\x08\x00'+ip+udp,('127.0.0.1',7001))
    def reply():
        end=time.time()+1.5
        while time.time()<end:
            try: f=s.recv(2000)
            except OSError: return None
            if f[12:14]==b'\x08\x00' and f[23]==17 and f[36:38]==b'\x00\x44':
                p=f[42:]; o={};i=240
                while i<len(p) and p[i]!=255:
                    if p[i]: o[p[i]]=p[i+2:i+2+p[i+1]]; i+=2+p[i+1]
                    else: i+=1
                return '.'.join(map(str,p[16:20])),{k:v.hex() for k,v in o.items()}
    for i in range(60):
        send(bytes((53,1,1))); r=reply()
        if r: break
    print('DISCOVER ->',r)
    send(bytes((53,1,3,50,4,192,168,0,77))); print('REQUEST for a foreign address ->',reply())
    a=bytes(map(int,r[0].split('.')))
    send(bytes((53,1,3,50,4))+a+bytes((54,4,192,168,0,9))); print('REQUEST naming another server ->',reply())
    send(bytes((53,1,3,50,4))+a+bytes((54,4,192,168,0,1))); print('REQUEST ->',reply()); time.sleep(2)
{'http':http,'dhcp':dhcp}[mode]()
