#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Pick the few root certificates the router needs from Debian's ca-certificates (2-byte length + DER each)."""
import base64, re, struct, sys
D = '/usr/share/ca-certificates/mozilla/'
WANT = ['ISRG_Root_X1', 'ISRG_Root_X2', 'DigiCert_Global_Root_G2', 'DigiCert_Global_Root_G3', 'DigiCert_Global_Root_CA', 'GTS_Root_R1', 'GTS_Root_R4', 'GlobalSign_ECC_Root_CA_-_R4', 'GlobalSign_Root_CA_-_R3',
        'USERTrust_ECC_Certification_Authority', 'USERTrust_RSA_Certification_Authority', 'Sectigo_Public_Server_Authentication_Root_E46', 'Sectigo_Public_Server_Authentication_Root_R46', 'SSL.com_TLS_ECC_Root_CA_2022', 'SSL.com_Root_Certification_Authority_ECC', 'SecureTrust_CA']
out = b''
for n in WANT:
    try: t = open(D + n + '.crt').read()
    except FileNotFoundError: print('missing root:', n, file=sys.stderr); continue
    der = base64.b64decode(''.join(re.search('-----BEGIN CERTIFICATE-----(.*?)-----END', t, re.S)[1].split()))
    out += struct.pack('>H', len(der)) + der
open(sys.argv[1], 'wb').write(out); print(len(out), 'bytes of root certificates', file=sys.stderr)
