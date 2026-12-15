# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Inputs of the desktop text port's Kotlin oracle (see tests/text_oracle.rs):
#   python3 gen_inputs.py <out dir> <smart-golden dir>
import json, os, random, struct, sys
OUT = sys.argv[1]
GOLD = sys.argv[2]
random.seed(20261215)

def esc(s):
    return s.replace('\\', '\\\\').replace('\t', '\\t').replace('\n', '\\n').replace('\r', '\\r')

names = ["Queen","David Bowie","Simon & Garfunkel","Earth, Wind & Fire","AC/DC","Beyoncé","Jay-Z","JAY-Z","米津玄師","Ado","YOASOBI","КИНО","Кино","Kino","Ёлка","Various Artists","various","VA","[unknown]","[traditional]","Anonymous","Unknown Artist","<unknown>","The Beatles","Beatles","Florence + the Machine","Malcolm X","X Japan","X-Japan","Brand X","Tyler, The Creator","Sigur Rós","Mötley Crüe","Dr. Dre","Snoop Dogg","Nate Dogg","Live","Air","Death","Mr. X","B\u0308jörk","Björk","Bjork","\U00020000\U00020001","ℌ𝔢𝔩𝔩𝔬","①②","İzel","DIŞ","Straße","Æon","Øystein","Łódź","Đorđe","Þór","Ψυχή","ΣΟΦΟΣ","Fairuz فيروز","हनी सिंह","Lil Jon","Ludacris","Pharrell Williams","Metro Boomin","Kosta T","Ghofra Z","Usher","Daft Punk","Maroon 5","Christina Aguilera","Johann Sebastian Bach","J.S. Bach","Gustav Mahler","Motörhead","Pink Floyd","Lee Rosevere","Kellee Maize","Ars Sonor","Chad Crouch","Kevin MacLeod","Rǫnd","Jay‐Z","Ninho 🎵","ＹＯＡＳＯＢＩ","The The","the","Океан Ельзи","Земфира","Ария","t.A.T.u.","Сплин","DJ Okawari","Nujabes","Shing02","Ólafur Arnalds","Hans Zimmer","John Williams","Ennio Morricone","2Pac","50 Cent","A$AP Rocky","$uicideboy$","Sunn O)))","!!!","+44","Brand New","Moderat","AIR","Mono","Remix","Interview","OST","Meme"]
ents = ["&amp;","&#38;","&#x26","&#X26b","&nbsp;","&eacute","&eacute;","&notit;","&lt;3","&amp","&#0;","&#xD800;","&#1114112;","&#99999999999;","&AMP;","&Auml","&frac12x","&#x1F600;","&quot;x&quot;","&apos;","&copy2026","&aaa;","&;"]
seps = [" & "," and "," AND "," x "," X ","×"," × "," vs. "," vs "," Vs. "," with "," With ",", ",","," ; ","; "," / ","/","＆","／","、"," feat. "," feat "," ft. ","ft."," ft "," featuring "," Feat. "," FT "," Featuring "," + "," - "," – "," — "," -","- ","\t"," \u00a0","  "," (feat. "," [ft. "," (with "," (featuring ",") ","] "," prod. "," prod by "," produced by "," (prod. by "," (by "," by "]
titles = ["Song","Get Lucky","Moves Like Jagger","Under Pressure","(feat. X)","[ft. Y & Z]","(Remix)","- Radio Edit","- Remastered 2011","(Pt. 2)","(Part II)","(Part XI)","(Part X)","(Live at Wembley)","(prod. by Metro Boomin)","[Prod by X]","(by Kosta T)","( by  Kosta T  )","[by  B  ]","- Live","\u2013 Live","\u2014 Mono","(Intro)","(intro mix)","(introduction)","(Movement \u0663)","((Pt. 2))","(Part 2\u00e9)","(part2)","(Act 1, Scene 2)","(Chapter 7)","(Chap. 3)","(vol. iii)","[Vol.3]","(Mvt. iv)","(Reprise)","(skit)","Happy Birthday","happy birthday to you","meme","Doge Meme","Memento","Interview","OST","ghost","radio edit","Radio","radio mix","radio  version","Talk Radio","Пісня (частина 2)","\U00020000intro","intro\U00020000","Remix","- Remix","Piano Sonata No. 14 - I. Adagio sostenuto","Orchestral Suite No. 3 in D Major, BWV 1068 - Air","Symphony No. 5 - Adagio","Comfortably Numb - Live","Help! - Mono","Killed by Death","Love - Song","SK - Beats - Ready for action","Song (feat. X) (Pt. 3)","Song\u00a0(Pt. 2)\u00a0","Song (outro)  - acoustic version","- remix","song -remix","song - remixed","song - x - remix","song - remix - x","song - éremix","Still D.R.E. (feat. Snoop Dogg)","Mask Off (prod. Metro Boomin)","Song produced  by B","Song prod.by B","Songfeat. B","Song feat B-C","karaoke version","originally performed by X","донбасс","смешарики","мультфильм","field recording","audiobook","sound effect","-мем"," мем","Обійми","東京","さくら","Dragostea","Cântec","Привет мир"]
genres = ["Hip-Hop","Hip Hop","Trip Hop","Rock / House","Electronic; Rock; Trip Hop; Alternative Rock; Hip Hop","Drum & Bass","Drum and Bass","Drum n Bass","R&B","Rhythm and Blues","Хип-хоп","хип хоп","русский рок","Русский Рок","авторская песня","Synthpop","Metalcore","Vaporwave","Vaporsomething","Children's Music","Internet Meme","Russian Chanson","Soundtrack; Video Game Music","Ambient; Drone","Eurodance; Dance-Pop","Spoken Word","radio","Pop; Radio ","Karaoke","lo-fi","Lo-Fi","<unknown>","Other","unknown","Hi-NRG","HI-NRG","Hi NRG","Post-Rock","Post-Punk","Pop","Anime OST","Ghost","Lost","Electro House","Lullaby","детские песни","Детская","patriotic","Ambient","Classical; Orchestral","эстрада","Эстрадная","рэп","Реп","Джаз","электроника","Электронная","танцевальная","electrohouse","technopop","Psytrance","Nightcore","Happy Hardcore","UK Garage","Progressive House","Hardcore Hip-Hop","Emo Rap","Horrorcore","Symphonic Metal","Dub Techno","New Romantic","Garage Rock","Progressive Rock","Hardcore Punk","Brazilian Phonk","Phonk","Chiptune","Trapeze","Popular","Eurodance","Europop","Eurodancer","Transcendental","Eurodance Rock","Hard Trance","Video Game Music","Music","Русская музыка","the music of","Experimental","Noise","Sound Art","Field Recordings","Musique Concrète","Audio Collage","Avant-Garde","Folk","Singer-Songwriter","Old-Time","Bluegrass","Country","Soul","Funk","Gospel","Jazz","Free Jazz","Bossa Nova","Latin","Reggae","Dancehall","Reggaeton","World","Celtic","Balkan","Middle East","North African","Asia-Far East","Kid-Friendly","Easy Listening","Lounge","Chill-out","Chillout","Downtempo","Meditation","Industrial","Shoegaze","Krautrock","Britpop","Power Pop","Kpop","K-Pop","J-Pop","Schlager","Chanson","Шансон","Фолк","Бард","Метал","Панк","Регги","Соул","Хаус","Техно","Эмбиент","Альтернатива","Классика","Классическая","Саундтрек","блюз","рок-н-ролл","поп-рок","Рок","Поп","Electro","House","Dance","electronic dance music","Big Room","Dubstep","Future Bass","deep house","Tech House","Future House","Bass House","Breakbeat","EDM","Trance","Techno","Hardstyle","drone","dungeon synth","sleep","minimalism","epic","instrumental","orchestral","comedy","tiktok","game","score","cinematic","western","library","Rock;;Pop","; ;Rock |Jazz","Pop,Rock/Jazz|Blues","synthwave","darkwave","speedcore","gabber","electroacoustic","bigbeat","Big Beat","exotica","african","indian","french","fado","brazilian","nursery","chamber pop","chamber","rock opera","symphonic rock","french house","hardcore rap","emo hip hop","speed garage","future garage","garage house","psychedelic trance","progressive trance","hardcore techno","no wave","chip music","alternative hip hop","acid jazz","big band","dream pop","dance pop","spoken","poetry","podcast","improv","improvisation","avantgarde","electropunk","folkpunk","jazzfunk","stoner","sludge","thrash","djent","grindcore","oi","screamo","emo","garage","dnb","jungle","drumnbass","idm","glitch","electronica","dance-pop","Pop / Rock","Hip-Hop/Rap","Rap/Hip Hop","Soundtrack/Score"]
words = ["feat","ft","featuring","prod","produced","by","and","x","vs","with","part","pt","vol","volume","chapter","chap","act","movement","mvt","intro","interlude","outro","reprise","prelude","overture","skit","remix","live","radio","edit","mix","version","meme","ost","the","happy","birthday","interview","mono","stereo","demo","dub","from","clean","vip","bonus","deluxe","ii","iv","xi","12","٣","2_","2é","é","Ж","ё","е","a","A","b"]
chars = [" ","\t","\u00a0","\u2009","\u3000","\u200b","\u0085","\u001c","\u000b","-","\u2013","\u2014","(",")","[","]","（","）","［","］","&",",","/",";",".","_","+","×","＆","／","、","é","Ж","ё","\u0301","\u0308","\u0327","\U00020000","𝔢","٣","1","2","I","V","x","X","a","f","t","#","'","\u2019","ﬁ","Å","ǅ","Ⅻ","Ω","ß","İ","ı","ς","Σ"]

def rand_combo():
    k = random.randint(1, 5)
    parts = []
    for i in range(k):
        pool = random.choice([names, names, titles, ents, words])
        parts.append(random.choice(pool))
        if i < k - 1:
            parts.append(random.choice(seps))
    return ''.join(parts)

def rand_chars():
    pool = chars + [w + ' ' for w in words] + [' ' + w for w in words]
    return ''.join(random.choice(pool) for _ in range(random.randint(1, 14)))

strings = []
seen = set()
def add(s):
    if s not in seen:
        seen.add(s); strings.append(s)
for s in names + titles + genres + ents + words + chars + seps: add(s)
for _ in range(30000): add(rand_combo())
for _ in range(15000): add(rand_chars())
for _ in range(5000): add(random.choice(genres) + random.choice([";", "; ", "/", " / ", ",", "|", " "]) + random.choice(genres))
# Long titles from parts.
for _ in range(5000): add(random.choice(names) + random.choice(seps) + random.choice(titles) + random.choice(['', ' ', ' - ', ' (', ')']) + random.choice(titles))
with open(os.path.join(OUT, 'strings.txt'), 'w') as f:
    for s in strings: f.write(esc(s) + '\n')

# Exclusion triples: name, credit, title.
with open(os.path.join(OUT, 'triples.txt'), 'w') as f:
    for _ in range(30000):
        name = random.choice([random.choice(names), rand_combo(), random.choice(words), random.choice(titles)])
        credit = random.choice([rand_combo(), random.choice(names), "", " "])
        title = random.choice([rand_combo(), random.choice(titles), "", random.choice(titles) + random.choice(seps) + random.choice(names)])
        f.write('\t'.join(esc(x) for x in (name, credit, title)) + '\n')

# gelu inputs: float bits.
vals = [0.0, -0.0, 1.0, -1.0, 0.5, -0.5, 1e-8, -1e-8, 1e-30, 3.4e38, -3.4e38, 1e-45, 9.0, -9.0, 10.0, 20.0, 22.0, -22.0, 100.0, 0.25, 0.375, 2.0, 3.0, 5.0, 8.0, 16.970562]
bits = [struct.unpack('<I', struct.pack('<f', v))[0] for v in vals]
bits += [0x7fc00000, 0x7f800000, 0xff800000, 0x00000001, 0x80000001, 0x007fffff]
for _ in range(40000):
    bits.append(struct.unpack('<I', struct.pack('<f', random.uniform(-12, 12)))[0])
for _ in range(10000):
    bits.append(struct.unpack('<I', struct.pack('<f', random.uniform(-0.05, 0.05)))[0])
for _ in range(10000):
    bits.append(random.getrandbits(32))
with open(os.path.join(OUT, 'gelu.txt'), 'w') as f:
    for b in bits: f.write('%08x\n' % b)

# Unicode sequences.
marks = ['\u0300','\u0301','\u0308','\u0327','\u0328','\u031b','\u0323','\u0345','\u05b0','\u0591','\u093c','\u094d','\u0e38','\u302a','\u3099','\u309a','\U0001d165','\U0001d16d','\u0f71','\u0f72','\u0f74','\u0f80','\u1dce','\u20d2']
bases = ['a','e','o','u','A','O','i','I','n','s','c','\u0391','\u03b9','\u0430','\u0418','\u05d0','\u0915','\u0e01','\u304b','\u30cf','\u1100','\u1161','\u11a8','\uac00','\uac01','\u1112','\u1175','\u11c2','\ufb01','\u212b','\u2126','\u1e9b','\u0344','\u0f73','\u0f75','\u0f81','\u0958','\U0001d15e','\u00c5','\u00e9','\u1ea0','\u01c4','\u3300','\u2460','\uff21','\u00bd','\u2075']
with open(os.path.join(OUT, 'unicode_seq.txt'), 'w') as f:
    for _ in range(30000):
        s = ''.join(random.choice(bases + marks + marks) for _ in range(random.randint(1, 8)))
        f.write(esc(s) + '\n')

# Libraries: TSV of descriptors.
libdir = os.path.join(OUT, 'libs'); os.makedirs(libdir, exist_ok=True)
fields = ['id','title','artist','album','genre','year','originalYear','durationMs','artists','fileName','folderPath','albumArtist','scannerAlbum']
for lib in sorted(os.listdir(os.path.join(GOLD, 'inputs'))):
    p = os.path.join(GOLD, 'inputs', lib, 'library.jsonl')
    if not os.path.exists(p): continue
    with open(p) as src, open(os.path.join(libdir, lib + '.tsv'), 'w') as dst:
        for line in src:
            d = json.loads(line)
            row = []
            for k in fields:
                v = d.get(k)
                if k == 'artists':
                    row.append(esc('\u001f'.join(v)) if v else '')
                elif v is None:
                    row.append('\\N')
                else:
                    row.append(esc(str(v)))
            dst.write('\t'.join(row) + '\n')
print(len(strings), 'strings')

# Synthetic libraries that exercise the paths the golden stands lack.
def write_lib(name, rows):
    with open(os.path.join(libdir, name + '.tsv'), 'w') as dst:
        for d in rows:
            out = []
            for k in fields:
                v = d.get(k)
                if k == 'artists':
                    out.append(esc('\u001f'.join(v)) if v else '')
                elif v is None:
                    out.append('\\N')
                else:
                    out.append(esc(str(v)))
            dst.write('\t'.join(out) + '\n')

src = [json.loads(l) for l in open(os.path.join(GOLD, 'inputs', 'L08_eclectic', 'library.jsonl'))]
rows = []
for i, d in enumerate(src):
    d = dict(d)
    d['id'] = 'S1-%d' % i
    if i % 5 == 0: d['artist'] = None
    elif i % 5 == 1: d['artist'] = random.choice(['Various Artists', '[unknown]', '', ' ', 'Unknown Artist'])
    if i % 7 == 0 and d.get('artist'): d['artists'] = [d['artist'], 'Someone Else']
    if i % 11 == 0: d['title'] = None
    if i % 13 == 0: d['albumArtist'] = random.choice(['Album Artist', 'Various Artists', None, ''])
    if i % 17 == 0: d['album'] = random.choice([None, '', '[unknown]', 'Greatest Hits']); d['scannerAlbum'] = None
    if i % 19 == 0: d['scannerAlbum'] = 'Scanner Album'
    if i % 23 == 0: d['fileName'] = random.choice(['01.mp3', 'track', '.mp3', 'Unknown.flac', None])
    rows.append(d)
write_lib('S1_synthetic-credits', rows)

albums = ['Hits', 'Live 1999', 'The Album', 'Greatest Hits', '[unknown]', '', None, 'Сборник', 'Best of']
rows = []
for i in range(1500):
    artist = random.choice([random.choice(names), rand_combo(), random.choice(names) + random.choice(seps) + random.choice(names), None, ''])
    d = {'id': 'S2-%d' % i, 'title': random.choice(titles + [rand_combo(), None]),
         'artist': artist, 'album': random.choice(albums), 'genre': random.choice(genres + [None]),
         'year': random.choice([None, 1970, 1985, 1999, 2010, 2024]), 'originalYear': random.choice([None, None, 1965]),
         'durationMs': random.choice([None, 180000]),
         'artists': random.choice([[], [], [random.choice(names), random.choice(names)], [random.choice(names)]]),
         'fileName': random.choice(['01.mp3', 'Song.flac', None, 'a.b.c.mp3']), 'folderPath': random.choice(['Music/A', 'Music/B', None]),
         'albumArtist': random.choice([None, None, 'Queen', 'Various Artists']), 'scannerAlbum': random.choice([None, None, 'Hits'])}
    rows.append(d)
write_lib('S2_synthetic-known', rows)
print('synthetic libs written')
