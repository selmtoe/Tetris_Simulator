def truth_rows(text):
    if '.' in text:
        head, cells = text.split('.', 1)
        empty = int(head, 36)
    else:
        empty, cells = (40, '') if not text else (0, text)
    rows = ['_' * 10] * empty + [cells[i:i + 10] for i in range(0, len(cells), 10)]
    rows = [r for r in rows if '_' in r]
    rows = rows[-40:] if len(rows) >= 40 else ['_' * 10] * (40 - len(rows)) + rows
    return rows[20:]
