// Exercise the unpacked release binary and the installed npm launcher.
'use strict';

const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { existsSync, writeFileSync } = require('node:fs');
const path = require('node:path');

const archive = [path.resolve('archive', process.platform === 'win32' ? 'fulgur.exe' : 'fulgur')];
const npm = [process.execPath, 'node_modules/@fulgur-rs/cli/bin/fulgur'];
const text = 'Fulgur 日本語';
const html = '<!doctype html><meta charset="utf-8"><p>' + text + '</p><img src="icon.png">';
writeFileSync('doc.html', html);
writeFileSync('bundled.html', html.replace('icon.png', 'virtual.png'));
writeFileSync('template.html', html.replace(text, '{{ name }}'));
writeFileSync('data.json', JSON.stringify({ name: text }));
writeFileSync('style.css', 'body { font-family: "Noto Sans JP"; }');

function render([exe, ...prefix], args) {
  const pdf = execFileSync(exe, [
    ...prefix, 'render', ...args, '--font', 'NotoSansJP-Regular.otf',
    '--css', 'style.css', '-o', '-',
  ], { input: html, timeout: 60000 });
  assert(pdf.toString('ascii', 0, 5) === '%PDF-', 'expected PDF on stdout');
  assert(pdf.includes('NotoSansJP-Regular'), 'missing bundled font');
  assert(pdf.includes('/Subtype /Image'), 'missing image');
  return pdf;
}

const bundled = ['doc.html', '--image', 'icon.png=icon.png'];
const defaultPdf = render(archive, bundled);
if (existsSync('blitz-only')) {
  assert(defaultPdf.equals(render([path.resolve('blitz-only')], bundled)),
    'enabling Raikiri changed the default PDF');
}
for (const cli of [archive, npm]) {
  console.log('Checking', cli);
  assert(defaultPdf.equals(render(cli, [...bundled, '--engine', 'blitz'])),
    'default and explicit Blitz differ');
  const engine = ['--engine', 'raikiri'];
  const file = render(cli, [...engine, 'doc.html']);
  render(cli, [...engine, '--stream', 'doc.html']);
  assert(file.equals(render(cli, [...engine, '--stdin'])), 'stdin and file differ');
  assert(file.equals(render(cli, [...engine, 'template.html', '--data', 'data.json'])),
    'expanded template and file differ');
  render(cli, [...engine, 'bundled.html', '--image', 'virtual.png=icon.png']);
}
