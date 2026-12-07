package dev.openpotato.remote

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class RemoteUrlTest {
    private fun ok(s: String) = parseRemoteUrl(s)
    private fun bad(s: String) = assertTrue(s, runCatching { parseRemoteUrl(s) }.isFailure)

    @Test fun accepts() {
        assertEquals("http://192.168.1.20:8686/?t=ab12", ok(" http://192.168.1.20:8686/?t=ab12 "))
        assertEquals("http://10.0.0.5:8686/?t=x", ok("10.0.0.5:8686/?t=x"))
        ok("http://172.16.0.1:8686/?t=x")
        ok("http://172.31.255.255/?x=1&t=x")
        ok("http://100.64.0.1:8686/?t=x")
        ok("http://100.127.1.1:8686/?t=x")
        ok("http://desk.local:8686/?t=x")
        ok("http://desk.tail1234.ts.net:8686/?t=x")
    }

    @Test fun rejects() {
        bad("https://192.168.1.20:8686/?t=x")
        bad("http://192.168.1.20:8686/")
        bad("http://192.168.1.20:8686/?t=")
        bad("http://192.168.1.20:8686/?tt=x")
        bad("http://8.8.8.8/?t=x")
        bad("http://172.32.0.1/?t=x")
        bad("http://100.128.0.1/?t=x")
        bad("http://010.0.0.1/?t=x")
        bad("http://0xa.0.0.1/?t=x")
        bad("http://192.168.1.300/?t=x")
        bad("http://192.168.1.2.evil.com/?t=x")
        bad("http://evil.com/?t=x")
        bad("http://[fd00::1]/?t=x")
        bad("javascript:alert(1)")
        bad("file:///sdcard/x?t=x")
        bad("")
        bad("not an address")
    }

    @Test fun pairingLinks() {
        val k = "A".repeat(42) + "_"
        val link = "https://openpotato.vyskatech.com/rc#k=$k&l=192.168.1.20:8686&t=ab12"
        assertEquals(Remote("http://192.168.1.20:8686/?t=ab12", link), parseInput(" $link "))
        assertEquals(Remote("http://192.168.1.20:8686/?t=ab12", null), parseInput("http://192.168.1.20:8686/?t=ab12"))
        for (s in listOf(
            "https://openpotato.vyskatech.com/rc#l=192.168.1.20:8686&t=ab12", // no key
            "https://openpotato.vyskatech.com/rc#k=short&l=192.168.1.20:8686&t=ab12",
            "https://openpotato.vyskatech.com/rc#k=$k&l=8.8.8.8:80&t=ab12", // not a LAN host
            "https://openpotato.vyskatech.com/rc#k=$k&l=192.168.1.20:8686", // no token
            "https://evil.example/rc#k=$k&l=192.168.1.20:8686&t=ab12",
            "http://openpotato.vyskatech.com/rc#k=$k&l=192.168.1.20:8686&t=ab12",
        )) assertTrue(s, runCatching { parseInput(s) }.isFailure)
    }

    @Test fun origins() {
        assertEquals(originOf("http://192.168.1.2/?t=a"), originOf("HTTP://192.168.1.2:80/?t=b"))
        assertTrue(originOf("http://192.168.1.2:8686/") != originOf("http://192.168.1.2:8687/"))
    }
}
