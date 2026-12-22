// Снимок окна без стола (FOSSAI_WINFORMS_HEADLESS): PNG без зависимостей - zlib из
// System.IO.Compression и свой CRC-32.

using System;
using System.IO;
using System.IO.Compression;

namespace FossAi.WinForms
{
    internal static class Png
    {
        private static uint[] table;

        private static uint Crc(byte[] data, int offset, int count, uint crc = 0xFFFFFFFF)
        {
            if (table == null)
            {
                var t = new uint[256];
                for (uint n = 0; n < 256; n++)
                {
                    uint c = n;
                    for (int k = 0; k < 8; k++)
                    {
                        c = (c & 1) != 0 ? 0xEDB88320 ^ (c >> 1) : c >> 1;
                    }
                    t[n] = c;
                }
                table = t;
            }
            for (int i = 0; i < count; i++)
            {
                crc = table[(crc ^ data[offset + i]) & 0xFF] ^ (crc >> 8);
            }
            return crc;
        }

        private static void Chunk(Stream output, string type, byte[] body)
        {
            var head = new byte[8];
            head[0] = (byte)(body.Length >> 24);
            head[1] = (byte)(body.Length >> 16);
            head[2] = (byte)(body.Length >> 8);
            head[3] = (byte)body.Length;
            for (int i = 0; i < 4; i++)
            {
                head[4 + i] = (byte)type[i];
            }
            output.Write(head, 0, 8);
            output.Write(body, 0, body.Length);
            uint crc = Crc(head, 4, 4);
            crc = Crc(body, 0, body.Length, crc) ^ 0xFFFFFFFF;
            output.Write(new[] { (byte)(crc >> 24), (byte)(crc >> 16), (byte)(crc >> 8), (byte)crc }, 0, 4);
        }

        // Точки 0x00RRGGBB (окно стола с PIXEL_BGR) строками сверху вниз.
        public static void Save(string path, uint[] pixels, int width, int height)
        {
            var raw = new MemoryStream();
            using (var z = new ZLibStream(raw, CompressionLevel.Fastest, true))
            {
                var row = new byte[1 + width * 3];
                for (int y = 0; y < height; y++)
                {
                    row[0] = 0;
                    for (int x = 0; x < width; x++)
                    {
                        uint p = pixels[y * width + x];
                        row[1 + x * 3] = (byte)(p >> 16);
                        row[2 + x * 3] = (byte)(p >> 8);
                        row[3 + x * 3] = (byte)p;
                    }
                    z.Write(row, 0, row.Length);
                }
            }
            var header = new byte[13];
            header[0] = (byte)(width >> 24);
            header[1] = (byte)(width >> 16);
            header[2] = (byte)(width >> 8);
            header[3] = (byte)width;
            header[4] = (byte)(height >> 24);
            header[5] = (byte)(height >> 16);
            header[6] = (byte)(height >> 8);
            header[7] = (byte)height;
            header[8] = 8;
            header[9] = 2;
            string temp = path + ".part";
            using (var file = File.Create(temp))
            {
                file.Write(new byte[] { 137, 80, 78, 71, 13, 10, 26, 10 }, 0, 8);
                Chunk(file, "IHDR", header);
                Chunk(file, "IDAT", raw.ToArray());
                Chunk(file, "IEND", Array.Empty<byte>());
            }
            File.Move(temp, path, true);
        }
    }
}
