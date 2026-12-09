// Ad-hoc browser check (repo has no browser suite). Usage: node admin_login_browser.mjs <distDir> <label>
import http from "node:http"; import fs from "node:fs"; import path from "node:path";
import { createRequire } from "node:module";
const require = createRequire(process.env.PW_DIR + "/");
const { chromium } = require("playwright-core");
const dist = path.resolve(process.argv[2]); const label = process.argv[3];
const types = { ".js":"text/javascript",".css":"text/css",".html":"text/html",".svg":"image/svg+xml",".txt":"text/plain" };
const srv = http.createServer((req,res)=>{
  const u = new URL(req.url,"http://x"); let f = path.join(dist, decodeURIComponent(u.pathname));
  if (!f.startsWith(dist) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) f = path.join(dist,"index.html");
  res.writeHead(200,{"content-type":types[path.extname(f)]||"application/octet-stream"}); fs.createReadStream(f).pipe(res);
});
await new Promise(r=>srv.listen(0,"127.0.0.1",r)); const base = `http://127.0.0.1:${srv.address().port}`;
const browser = await chromium.launch({ headless:true, args:["--no-sandbox"] });
const results = [];
async function visit(pathname, opts={}) {
  const ctx = await browser.newContext(); const page = await ctx.newPage();
  const assets = [], errors = [], apis = [];
  page.on("console", m=>{ if (m.type()==="error") errors.push(m.text().slice(0,200)); });
  page.on("pageerror", e=>errors.push("pageerror: "+String(e).slice(0,200)));
  page.on("request", r=>{ const u=new URL(r.url()); if (u.origin===base && u.pathname.startsWith("/assets/") && u.pathname.endsWith(".js")) assets.push(u.pathname.split("/").pop()); });
  await page.route("https://api.example.invalid/**", r=>{ if (r.request().method()==="OPTIONS") return r.fulfill({status:204,headers:{"access-control-allow-origin":base,"access-control-allow-credentials":"true","access-control-allow-headers":"*","access-control-allow-methods":"*"}}); apis.push(new URL(r.request().url()).pathname); r.fulfill({status:401,contentType:"application/json",body:JSON.stringify({detail:"unauthenticated"}),headers:{"access-control-allow-origin":base,"access-control-allow-credentials":"true","access-control-allow-headers":"*"}}); });
  await page.route("**/*", r=>{ const u=r.request().url(); if (u.startsWith(base)||u.startsWith("https://api.example.invalid")) return r.fallback(); r.abort(); });
  const t0=Date.now(); await page.goto(base+pathname,{waitUntil:"load"});
  let sel=null; try { await page.waitForSelector(opts.wait||"input",{timeout:8000}); sel=true; } catch { sel=false; }
  const body=(await page.evaluate(()=>document.body.innerText)).slice(0,160).replace(/\s+/g," ");
  const inputs = await page.locator("input").count(); const url=page.url().replace(base,"");
  results.push({label,path:pathname,finalUrl:url,renderedInput:sel,inputs,ms:Date.now()-t0,jsChunks:assets.filter((v,i,a)=>a.indexOf(v)===i),adminChunkRequested:assets.some(a=>/^Admin/.test(a)),apiCalls:apis.length,consoleErrors:errors,body});
  await ctx.close();
}
await visit("/admin/login");
await visit("/admin/dashboard/x");
await visit("/", {wait:"body"});
await browser.close(); srv.close();
console.log(JSON.stringify(results,null,1));
