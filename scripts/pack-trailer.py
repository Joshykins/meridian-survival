"""Build the in-game copy of the shipped trailer. Only authoring needs ffmpeg."""
import pathlib
import struct
import subprocess
import tempfile

media = pathlib.Path(__file__).resolve().parents[1] / 'data/arcade/media/survival'
source = ['ffmpeg', '-loglevel', 'error', '-i', str(media / 'trailer.mp4')]
with tempfile.TemporaryDirectory() as tmp:
    subprocess.run(source + ['-vf', 'fps=24,scale=768:432', '-q:v', '5', str(pathlib.Path(tmp) / '%05d.jpg')], check=True)
    frames = sorted(pathlib.Path(tmp).glob('*.jpg'))
    pcm = subprocess.check_output(source + ['-vn', '-ar', '24000', '-ac', '2', '-f', 's16le', '-'])
    with (media / 'trailer.mcv').open('wb') as out:
        out.write(struct.pack('<4sII', b'MCV1', len(frames), len(pcm)))
        out.write(pcm)
        for frame in frames:
            data = frame.read_bytes()
            out.write(struct.pack('<I', len(data)))
            out.write(data)
