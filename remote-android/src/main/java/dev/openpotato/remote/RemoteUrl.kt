package dev.openpotato.remote

import java.net.URI

/**
 * Checks an address from the QR code or the keyboard and returns it as a full http:// URL.
 * Throws IllegalArgumentException with a message meant for the user.
 * Only plain-HTTP LAN addresses carrying an access token (?t=...) are accepted.
 */
fun parseRemoteUrl(input: String): String {
    val text = input.trim().let { if ("://" in it) it else "http://$it" }
    val uri = runCatching { URI(text) }.getOrNull()
    requireNotNull(uri?.host) {
        "That doesn't look like an OpenPotato address. It looks like http://192.168.1.20:8686/?t=…"
    }
    require(uri.scheme.equals("http", ignoreCase = true)) {
        "The address must start with http://. The remote only works on your own network."
    }
    require(isLanHost(uri.host.lowercase())) {
        "${uri.host} isn't on your local network. Use the address OpenPotato shows on your PC."
    }
    require(uri.rawQuery.orEmpty().split('&').any { it.startsWith("t=") && it.length > 2 }) {
        "The address is missing its access code (the ?t=… part). Scan the QR code, or copy the whole address."
    }
    return uri.toString()
}

const val SITE_ORIGIN = "https://openpotato.vyskatech.com:443"

/** A PC as the app stores it: its LAN address and, from a QR pairing link, the relay page. */
data class Remote(val lanUrl: String, val pairUrl: String?)

/**
 * Accepts what the QR code holds now, https://openpotato.vyskatech.com/rc#k=…&l=host:port&t=…,
 * and the older plain LAN address. The pairing link is kept whole (the page reaches the PC
 * through the relay with k) and its l and t give the LAN address, which is tried first.
 */
fun parseInput(input: String): Remote {
    val text = input.trim()
    val uri = runCatching { URI(text) }.getOrNull()
    if (uri != null && uri.scheme.equals("https", true) && originOf(text) == SITE_ORIGIN && uri.path?.trimEnd('/') == "/rc") {
        val f = uri.rawFragment.orEmpty().split('&').mapNotNull { p -> p.split('=', limit = 2).takeIf { it.size == 2 } }
            .associate { (k, v) -> k to v }
        val k = f["k"].orEmpty()
        val (l, t) = f["l"].orEmpty() to f["t"].orEmpty()
        require(k.length == 43 && k.all { it.isLetterOrDigit() || it == '-' || it == '_' } && l.isNotEmpty() && t.isNotEmpty()) {
            "This QR code link is incomplete. Scan it again from OpenPotato's Phone remote."
        }
        return Remote(parseRemoteUrl("http://$l/?t=$t"), "https://openpotato.vyskatech.com/rc#k=$k&l=$l&t=$t")
    }
    return Remote(parseRemoteUrl(text), null)
}

/** Private IPv4 ranges, Tailscale's CGNAT range, mDNS (.local) and MagicDNS (.ts.net) names. */
internal fun isLanHost(host: String): Boolean {
    if (host.endsWith(".local") || host.endsWith(".ts.net")) return true
    val parts = host.split('.')
    // Plain decimal only: the WebView reads "010.1.1.1" as octal (8.1.1.1) and "0xa" as hex.
    if (parts.size != 4 || parts.any { it.isEmpty() || it.length > 3 || !it.all(Char::isDigit) || (it.length > 1 && it[0] == '0') }) return false
    val n = parts.map(String::toInt)
    if (n.any { it > 255 }) return false
    val (a, b) = n
    return a == 10 || (a == 172 && b in 16..31) || (a == 192 && b == 168) || (a == 100 && b in 64..127)
}

/** "http://host:port", used to match a saved PC and to keep the WebView on that PC. */
fun originOf(url: String): String? = runCatching {
    val u = URI(url)
    val scheme = u.scheme.lowercase()
    "$scheme://${u.host.lowercase()}:${if (u.port != -1) u.port else if (scheme == "https") 443 else 80}"
}.getOrNull()
