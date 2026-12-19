# A stand-in agency for tests: every path answers a tiny GTFS-R feed, Sydney's realtime
# ferries answer an HTML error page, timetable paths answer a small zip (ETag, Range).
# Writes the calls it got (key headers masked) to calls.json in the current folder, and
# answers them at /_calls.
import http.server, io, sys, time, zipfile, json
def feed(ts):
    h = bytes([0x0a,3])+b'2.0'+bytes([0x18])
    v=ts; out=b''
    while True:
        b=v&0x7f; v>>=7
        if v: out+=bytes([b|0x80])
        else: out+=bytes([b]); break
    h+=out
    return bytes([0x0a,len(h)])+h
buf=io.BytesIO(); z=zipfile.ZipFile(buf,'w'); z.writestr('stops.txt','stop_id,stop_name\n1,A\n'); z.close(); ZIP=buf.getvalue()
calls=[]
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self,*a): pass
    def do_GET(self):
        if self.path == '/_calls':
            b=json.dumps(calls).encode(); self.send_response(200); self.send_header('Content-Length',len(b)); self.end_headers(); self.wfile.write(b); return
        keyhdr={k.lower():('<set>' if v else '') for k,v in self.headers.items() if k.lower() in ('keyid','ocp-apim-subscription-key','authorization')}
        auth=self.headers.get('Authorization','')
        if auth.startswith('Basic '):
            import base64
            try: d=base64.b64decode(auth[6:]).decode()
            except Exception: d=''
            keyhdr['authorization']='Basic <id:secret>' if ':' in d and d.split(':',1)[0] and d.split(':',1)[1] else 'Basic <BAD>'
        elif auth.startswith('apikey '):
            keyhdr['authorization']='apikey <set>'
        calls.append({'t':round(time.time(),1),'path':self.path,'keys':keyhdr,'accept':self.headers.get('Accept')})
        open('calls.json','w').write(json.dumps(calls,indent=0))
        if 'ferries/sydneyferries' in self.path and 'realtime' in self.path:
            b=b'<html>Rate limit</html>'; self.send_response(200); self.send_header('Content-Length',len(b)); self.end_headers(); self.wfile.write(b); return
        if '/schedule/' in self.path or self.path.endswith('.zip'):
            if self.headers.get('If-None-Match')=='"z1"':
                self.send_response(304); self.end_headers(); return
            rg=self.headers.get('Range')
            if rg and rg.startswith('bytes='):
                a,b=rg[6:].split('-'); a=int(a); b=int(b) if b else len(ZIP)-1; part=ZIP[a:b+1]
                self.send_response(206); self.send_header('Content-Range',f'bytes {a}-{b}/{len(ZIP)}'); self.send_header('Content-Length',len(part)); self.end_headers(); self.wfile.write(part); return
            self.send_response(200); self.send_header('ETag','"z1"'); self.send_header('Accept-Ranges','bytes'); self.send_header('Content-Length',len(ZIP)); self.end_headers(); self.wfile.write(ZIP); return
        b=feed(int(time.time()))
        self.send_response(200); self.send_header('Content-Type','application/x-protobuf'); self.send_header('Content-Length',len(b)); self.end_headers(); self.wfile.write(b)
http.server.ThreadingHTTPServer(('127.0.0.1',9790),H).serve_forever()
