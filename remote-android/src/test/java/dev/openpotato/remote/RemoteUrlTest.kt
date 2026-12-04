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

    @Test fun origins() {
        assertEquals(originOf("http://192.168.1.2/?t=a"), originOf("HTTP://192.168.1.2:80/?t=b"))
        assertTrue(originOf("http://192.168.1.2:8686/") != originOf("http://192.168.1.2:8687/"))
    }
}
