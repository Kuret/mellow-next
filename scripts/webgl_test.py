"""Local animated page shared by the Windows and Linux graphics checks."""

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread

PAGE = b"""<!doctype html>
<title>WebGL unavailable</title>
<style>*{margin:0}canvas{display:block;width:100vw;height:100vh}</style>
<canvas id=surface></canvas>
<script>
  const gl=surface.getContext('webgl2',{antialias:false, alpha:false});
  const info=gl.getExtension('WEBGL_debug_renderer_info');
  document.title='WebGL2 '+(info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : 'unknown');
  let frame=0;
  function paint() {
    const scale=devicePixelRatio, w=Math.round(innerWidth*scale), h=Math.round(innerHeight*scale);
    if(surface.width!==w || surface.height!==h) {
      surface.width=w;
      surface.height=h;
    }
    function fill(x,y,width,height,r,g,b) {
      gl.scissor(x,y,width,height);
      gl.clearColor(r/255,g/255,b/255,1);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
    gl.enable(gl.SCISSOR_TEST);
    frame=(frame+1)%256;
    fill(0,0,w,h,64,frame,191);
    fill(0,h-95*scale,95*scale,95*scale,48*scale,80,219);
    fill(w-95*scale,0,95*scale,95*scale,229,48*scale,110);
    requestAnimationFrame(paint);
  }
  requestAnimationFrame(paint);
</script>"""


@contextmanager
def site(page=PAGE, *, gecko=None):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path != "/animation":
                self.send_error(404)
                return
            body = (
                gecko
                if gecko and "Firefox/" in self.headers.get("User-Agent", "")
                else page
            )
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}/animation"
        finally:
            server.shutdown()
            thread.join()


def matches(rgb, color):
    return all(b is None or abs(a - b) <= 2 for a, b in zip(rgb, color, strict=True))
