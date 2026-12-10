#!/usr/bin/env python3
"""Documentation tool for the FossAi SDK for C#.

  docs_tool.py api  --en <FossAi.Sdk.xml> --ru <ru/FossAi.Sdk.xml> --out <docs/sdk>
      Generates docs/sdk/{en,ru}/api/<Namespace>.md (one file per namespace) and api/README.md
      from the XML documentation files.
  docs_tool.py html --src <docs/sdk> --out <dir>
      Converts docs/sdk/{en,ru}/**/*.md to simple HTML (README.md -> index.html) plus a language chooser.

Standard library only (no 'markdown' module needed).
"""
import argparse, html, os, re, sys
import xml.etree.ElementTree as ET

NS_TEXT = {
    'en': {
        'FossAi': 'Runtime detection and the API version.',
        'FossAi.Notifications': 'Desktop notifications.',
        'FossAi.Shell': 'Integration with the desktop shell (tray icon).',
        'FossAi.SystemInfo': 'Information about the OS and the computer.',
        'FossAi.Packages': 'The package the program runs from.',
        'FossAi.Native': 'Raw kernel calls (unstable).',
    },
    'ru': {
        'FossAi': 'Определение среды и версия API.',
        'FossAi.Notifications': 'Уведомления рабочего стола.',
        'FossAi.Shell': 'Взаимодействие с оболочкой рабочего стола (значок в трее).',
        'FossAi.SystemInfo': 'Сведения об ОС и компьютере.',
        'FossAi.Packages': 'Пакет, из которого запущена программа.',
        'FossAi.Native': 'Сырые вызовы ядра (нестабильно).',
    },
}
LABELS = {
    'en': dict(title='API reference', generated='Generated from FossAi.Sdk.xml. Do not edit by hand: run tools/fossai-sdk-installer/docs_tool.py api.',
               ns='Namespace', what='Contents', types='Types', fields='Constants and fields', props='Properties', methods='Methods',
               events='Events', params='Parameters', returns='Returns', exc='Exceptions', back='API overview', ctor='Constructor'),
    'ru': dict(title='Справочник API', generated='Сгенерировано из FossAi.Sdk.xml. Не правьте вручную: запустите tools/fossai-sdk-installer/docs_tool.py api.',
               ns='Пространство имён', what='Содержимое', types='Типы', fields='Константы и поля', props='Свойства', methods='Методы',
               events='События', params='Параметры', returns='Возвращает', exc='Исключения', back='Обзор API', ctor='Конструктор'),
}
SHORT = {'String': 'string', 'Int32': 'int', 'Int64': 'long', 'Boolean': 'bool', 'Object': 'object', 'Void': 'void'}


def short_type(t):
    out = t.endswith('@')
    t = t.rstrip('@').split('.')[-1]
    t = SHORT.get(t, t)
    return ('out ' if out else '') + t


def split_params(s):
    res, depth, cur = [], 0, ''
    for ch in s:
        if ch in '{[(': depth += 1
        if ch in '}])': depth -= 1
        if ch == ',' and depth == 0:
            res.append(cur); cur = ''
        else:
            cur += ch
    if cur: res.append(cur)
    return res


def inline(el):
    """Render the mixed content of an XML doc element to markdown."""
    s = html.escape(el.text or '', quote=False) if False else (el.text or '')
    for ch in el:
        tag = ch.tag
        if tag == 'c':
            s += '`' + ''.join(ch.itertext()) + '`'
        elif tag == 'see':
            cref = ch.get('cref', '')
            name = cref.split(':', 1)[-1]
            name = name.split('(')[0].replace('`', '')
            parts = name.split('.')
            s += '`' + '.'.join(parts[-2:] if len(parts) > 1 else parts) + '`'
        elif tag == 'paramref':
            s += '`' + ch.get('name', '') + '`'
        elif tag == 'b':
            s += '**' + ''.join(ch.itertext()) + '**'
        elif tag == 'para':
            s += '\n\n' + inline(ch).strip() + '\n\n'
        else:
            s += ''.join(ch.itertext())
        s += ch.tail or ''
    return re.sub(r'[ \t]*\n[ \t]*', ' ', s).replace(' \n\n ', '\n\n').strip() if '\n\n' not in s else \
        '\n\n'.join(re.sub(r'\s+', ' ', p).strip() for p in s.split('\n\n') if p.strip())


def load(path):
    root = ET.parse(path).getroot()
    mem = {}
    for m in root.iter('member'):
        mem[m.get('name')] = m
    return mem


def type_of(member_id, types):
    body = member_id[2:].split('(')[0]
    best = ''
    for t in types:
        if (body.startswith(t + '.')) and len(t) > len(best):
            best = t
    return best


def render(lang, mem, out_dir):
    L = LABELS[lang]
    types = sorted(k[2:] for k in mem if k.startswith('T:') and not k[2:].startswith('FossAi.Internal.'))
    by_ns = {}
    for t in types:
        by_ns.setdefault(t.rsplit('.', 1)[0], []).append(t)
    os.makedirs(out_dir, exist_ok=True)
    nss = sorted(by_ns, key=lambda n: (n != 'FossAi', n))
    for ns in nss:
        lines = ['# ' + ns, '', NS_TEXT[lang].get(ns, ''), '', '[' + L['back'] + '](README.md)', '', '_' + L['generated'] + '_', '']
        for t in by_ns[ns]:
            tshort = t.rsplit('.', 1)[1]
            lines += ['## ' + tshort, '', '`' + t + '`', '']
            summ = mem['T:' + t].find('summary')
            if summ is not None:
                lines += [inline(summ), '']
            groups = {'F': [], 'P': [], 'M': [], 'E': []}
            for k in mem:
                if k[0] in groups and k[1] == ':' and type_of(k, [t]) == t and k[2:].split('(')[0].count('.') == t.count('.') + 1:
                    groups[k[0]].append(k)
            for kind, label in (('F', 'fields'), ('P', 'props'), ('M', 'methods'), ('E', 'events')):
                ks = groups[kind]
                if not ks: continue
                ks.sort(key=lambda k: (not ('#ctor' in k), k))
                lines += ['### ' + L[label], '']
                for k in ks:
                    m = mem[k]
                    name = k[2:].split('(')[0].rsplit('.', 1)[1]
                    pnames = [p.get('name') for p in m.findall('param')]
                    sig = name
                    if kind == 'M':
                        ptypes = split_params(k[k.index('(') + 1:-1]) if '(' in k else []
                        if name == '#ctor':
                            name = tshort; sig = tshort
                        pairs = []
                        for i, pt in enumerate(ptypes):
                            pn = pnames[i] if i < len(pnames) else 'arg' + str(i)
                            pairs.append(short_type(pt) + ' ' + pn)
                        sig = name + '(' + ', '.join(pairs) + ')'
                    lines += ['#### `' + sig + '`', '']
                    s = m.find('summary')
                    if s is not None: lines += [inline(s), '']
                    if m.findall('param'):
                        lines += ['**' + L['params'] + '**', '']
                        for p in m.findall('param'):
                            lines.append('- `' + p.get('name') + '` - ' + inline(p))
                        lines.append('')
                    r = m.find('returns')
                    if r is not None: lines += ['**' + L['returns'] + '** ' + inline(r), '']
                    for e in m.findall('exception'):
                        lines += ['**' + L['exc'] + '** `' + e.get('cref', '').split(':')[-1].split('.')[-1] + '` - ' + inline(e), '']
        open(os.path.join(out_dir, ns + '.md'), 'w', encoding='utf-8', newline='\n').write('\n'.join(lines).rstrip() + '\n')
    idx = ['# ' + L['title'], '', '_' + L['generated'] + '_', '', '| ' + L['ns'] + ' | ' + L['what'] + ' |', '|---|---|']
    for ns in nss:
        idx.append('| [' + ns + '](' + ns + '.md) | ' + NS_TEXT[lang].get(ns, '') + ' |')
    idx.append('')
    open(os.path.join(out_dir, 'README.md'), 'w', encoding='utf-8', newline='\n').write('\n'.join(idx))
    return nss


# ---------------- markdown -> html ----------------
CSS = """body{font-family:Segoe UI,Arial,sans-serif;max-width:60em;margin:2em auto;padding:0 1em;line-height:1.5;color:#1f2328}
code,pre{font-family:Consolas,monospace;background:#f3f4f6;border-radius:4px}code{padding:.1em .3em}pre{padding:.8em;overflow:auto}pre code{padding:0;background:none}
table{border-collapse:collapse;margin:1em 0}td,th{border:1px solid #d0d7de;padding:.35em .7em;text-align:left;vertical-align:top}th{background:#f6f8fa}
a{color:#0969da}h1,h2{border-bottom:1px solid #d8dee4;padding-bottom:.2em}"""


def link_target(u):
    if re.match(r'^[a-z]+:', u): return u
    u = re.sub(r'(^|/)README\.md', r'\1index.html', u)
    return re.sub(r'\.md(#|$)', r'.html\1', u)


def inl(s):
    parts = re.split(r'(`[^`]+`)', s)
    out = []
    for p in parts:
        if p.startswith('`') and p.endswith('`') and len(p) > 1:
            out.append('<code>' + html.escape(p[1:-1], quote=False) + '</code>')
        else:
            p = html.escape(p, quote=False)
            p = re.sub(r'\*\*(.+?)\*\*', r'<b>\1</b>', p)
            p = re.sub(r'(?<![\w*])_(.+?)_(?![\w*])', r'<i>\1</i>', p)
            p = re.sub(r'\[([^\]]+)\]\(([^)]+)\)', lambda m: '<a href="' + link_target(m.group(2)) + '">' + m.group(1) + '</a>', p)
            out.append(p)
    return ''.join(out)


def md2html(text, title):
    lines = text.replace('\r\n', '\n').split('\n')
    out, i = [], 0
    while i < len(lines):
        ln = lines[i]
        if ln.startswith('```'):
            i += 1; buf = []
            while i < len(lines) and not lines[i].startswith('```'):
                buf.append(lines[i]); i += 1
            i += 1
            out.append('<pre><code>' + html.escape('\n'.join(buf), quote=False) + '</code></pre>')
        elif re.match(r'^#{1,6} ', ln):
            n = len(ln.split(' ')[0])
            out.append('<h%d>%s</h%d>' % (n, inl(ln[n + 1:]), n)); i += 1
        elif ln.startswith('|'):
            rows = []
            while i < len(lines) and lines[i].startswith('|'):
                rows.append([c.strip() for c in lines[i].strip().strip('|').split('|')]); i += 1
            hdr, body = rows[0], [r for r in rows[1:] if not all(re.match(r'^:?-+:?$', c) for c in r)]
            t = '<table><tr>' + ''.join('<th>' + inl(c) + '</th>' for c in hdr) + '</tr>'
            for r in body: t += '<tr>' + ''.join('<td>' + inl(c) + '</td>' for c in r) + '</tr>'
            out.append(t + '</table>')
        elif re.match(r'^(- |\d+\. )', ln):
            ordered = ln[0].isdigit()
            items = []
            while i < len(lines) and (re.match(r'^(- |\d+\. )', lines[i]) or (lines[i].startswith('  ') and items and lines[i].strip())):
                if re.match(r'^(- |\d+\. )', lines[i]):
                    items.append(re.sub(r'^(- |\d+\. )', '', lines[i]))
                else:
                    items[-1] += ' ' + lines[i].strip()
                i += 1
            tag = 'ol' if ordered else 'ul'
            out.append('<%s>%s</%s>' % (tag, ''.join('<li>' + inl(x) + '</li>' for x in items), tag))
        elif not ln.strip():
            i += 1
        else:
            buf = []
            while i < len(lines) and lines[i].strip() and not re.match(r'^(```|#{1,6} |\||- |\d+\. )', lines[i]):
                buf.append(lines[i].strip()); i += 1
            out.append('<p>' + inl(' '.join(buf)) + '</p>')
    return '<!DOCTYPE html>\n<html><head><meta charset="utf-8"><title>%s</title><style>%s</style></head><body>\n%s\n</body></html>\n' % (
        html.escape(title), CSS, '\n'.join(out))


def cmd_html(src, out):
    for lang in ('en', 'ru'):
        base = os.path.join(src, lang)
        for root, _, files in os.walk(base):
            for f in files:
                if not f.endswith('.md'): continue
                p = os.path.join(root, f)
                rel = os.path.relpath(p, base)
                dst = os.path.join(out, lang, re.sub(r'README\.md$', 'index.html', rel[:-3] + '.md') if f == 'README.md' else rel[:-3] + '.html')
                if f == 'README.md': dst = os.path.join(out, lang, os.path.dirname(rel), 'index.html')
                os.makedirs(os.path.dirname(dst), exist_ok=True)
                text = open(p, encoding='utf-8').read()
                title = text.split('\n', 1)[0].lstrip('# ').strip()
                open(dst, 'w', encoding='utf-8', newline='\n').write(md2html(text, title))
    open(os.path.join(out, 'index.html'), 'w', encoding='utf-8', newline='\n').write(
        '<!DOCTYPE html><html><head><meta charset="utf-8"><title>FossAi SDK for C#</title><style>' + CSS +
        '</style></head><body><h1>FossAi SDK for C#</h1><ul><li><a href="en/index.html">English</a></li>'
        '<li><a href="ru/index.html">Русский</a></li></ul></body></html>\n')


def main():
    ap = argparse.ArgumentParser()
    sp = ap.add_subparsers(dest='cmd', required=True)
    a = sp.add_parser('api'); a.add_argument('--en', required=True); a.add_argument('--ru', required=True); a.add_argument('--out', required=True)
    h = sp.add_parser('html'); h.add_argument('--src', required=True); h.add_argument('--out', required=True)
    args = ap.parse_args()
    if args.cmd == 'api':
        for lang, path in (('en', args.en), ('ru', args.ru)):
            nss = render(lang, load(path), os.path.join(args.out, lang, 'api'))
        print('api docs:', ', '.join(nss))
    else:
        cmd_html(args.src, args.out)
        print('html docs ->', args.out)


if __name__ == '__main__':
    main()
