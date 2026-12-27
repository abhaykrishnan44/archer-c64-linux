# SPDX-License-Identifier: GPL-2.0-only
"""Follow every port isolation write: a port may send to port n if bit n is set.
Ports: 0 wan, 1-4 lan, 6 CPU."""
import sys
m={i:None for i in range(11)}; bad=0; before=0; steps=0; reset=False
for l in open(sys.argv[1],errors='replace'):
    t=l.split()
    if 'switch chip reset' in l: m={i:0x7ff for i in m}; reset=True; print('chip reset: every port reaches every port')
    if l.startswith('#') and ('join' in l or 'left' in l or 'leave' in l): print(l.strip())
    if len(t)>2 and t[0]=='SW':
        a=int(t[1],16)
        if 0x8a2<=a<=0x8ac:
            m[a-0x8a2]=int(t[2],16); steps+=1
            if all(v is not None for v in m.values()):
                leak=[(p,'%03x'%v) for p,v in m.items() if (p==0 and v&0x1e) or (1<=p<=4 and v&1)]
                if leak: bad+=1; last=leak
                elif reset: print('WAN and LAN separate after',before,'other switch writes and',steps,'isolation writes since the reset'); reset=False
        elif reset: before+=1
    if '# all joined' in l or '# lan4 left' in l: print('  masks:',{('wan','lan1','lan2','lan3','lan4',5,'cpu')[p]:'%03x'%m[p] for p in (0,1,2,3,4,6)})
    if '# all joined' in l: assert m[0]&0x1e==0 and all(m[p]&0x5e==0x5e&~(1<<p) or m[p]&0x5e==0x5e for p in range(1,5)),'masks wrong'
    if not reset and len(t)>2 and t[0]=='SW' and any(v is not None and ((p==0 and v&0x1e) or (1<=p<=4 and v&1)) for p,v in m.items()): sys.exit('LEAK '+l)
print('isolation writes:',steps,'- no WAN/LAN path after the first set')
