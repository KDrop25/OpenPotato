package dev.openpotato.remote

import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.TextUtils
import android.view.Gravity
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.view.WindowInsets
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.EditText
import android.widget.ImageButton
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toolbar
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewFeature
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import org.json.JSONArray
import org.json.JSONObject

/** One screen: the PC list / add form, or the remote page of one PC in a WebView. */
class MainActivity : Activity() {
    /** url: LAN address (tried first); pair: the relay page from a QR pairing link, if any. */
    private class Pc(var name: String, var url: String, var pair: String?)

    private val prefs by lazy { getSharedPreferences("remote", MODE_PRIVATE) }
    private val pcs = mutableListOf<Pc>() // in the order they were added
    private var current: Pc? = null
    private var onRelay = false // showing current's relay page because its LAN address failed
    private var loadFailed = false
    private val handler = Handler(Looper.getMainLooper())
    private val timeout = Runnable {
        web.stopLoading()
        fail("Your PC didn't answer.")
    }

    private lateinit var web: WebView
    private lateinit var connect: View
    private lateinit var status: View
    private lateinit var address: EditText
    private lateinit var error: TextView
    private var backCallback: Any? = null // OnBackInvokedCallback on API 33+

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)
        setActionBar(findViewById<Toolbar>(R.id.toolbar))
        if (Build.VERSION.SDK_INT >= 35) {
            // Edge-to-edge is enforced from Android 15: pad for the bars, cutout and keyboard.
            findViewById<View>(R.id.root).setOnApplyWindowInsetsListener { v, insets ->
                val i = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
                v.setPadding(i.left, i.top, i.right, i.bottom)
                WindowInsets.CONSUMED
            }
        }
        web = findViewById(R.id.web)
        connect = findViewById(R.id.connect)
        status = findViewById(R.id.status)
        address = findViewById(R.id.address)
        error = findViewById(R.id.error)
        setUpWebView()

        findViewById<Button>(R.id.scan).setOnClickListener { scan() }
        findViewById<Button>(R.id.go).setOnClickListener { submit(address.text.toString()) }
        address.setOnEditorActionListener { _, id, _ ->
            (id == EditorInfo.IME_ACTION_GO).also { if (it) submit(address.text.toString()) }
        }
        findViewById<Button>(R.id.retry).setOnClickListener { current?.let(::open) }
        findViewById<Button>(R.id.other).setOnClickListener { showConnect() }

        loadPcs()
        if (intent?.dataString != null) return submit(intent.dataString!!) // opened from the QR link
        val last = prefs.getString("last", null)
        val first = pcs.firstOrNull { originOf(it.url) == last } ?: pcs.firstOrNull()
        if (first != null) open(first) else showConnect()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        intent.dataString?.let(::submit)
    }

    private fun setUpWebView() {
        web.setBackgroundColor(getColor(R.color.bg))
        web.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true // the page keeps its token in localStorage
            allowFileAccess = false
            allowContentAccess = false
            // The page has its own light and dark styles; don't let WebView invert it.
            if (Build.VERSION.SDK_INT >= 33) isAlgorithmicDarkeningAllowed = false
        }
        // Below 13, WebView reports light to the page unless force-dark is on, and then inverts it by default.
        // Ask it to report dark and use only the page's own dark styles.
        val night = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
        @Suppress("DEPRECATION")
        if (Build.VERSION.SDK_INT < 33 && night &&
            WebViewFeature.isFeatureSupported(WebViewFeature.FORCE_DARK) &&
            WebViewFeature.isFeatureSupported(WebViewFeature.FORCE_DARK_STRATEGY)
        ) {
            WebSettingsCompat.setForceDarkStrategy(web.settings, WebSettingsCompat.DARK_STRATEGY_WEB_THEME_DARKENING_ONLY)
            WebSettingsCompat.setForceDark(web.settings, WebSettingsCompat.FORCE_DARK_ON)
        }
        web.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                val url = request.url.toString()
                val here = current?.let { if (onRelay) SITE_ORIGIN else originOf(it.url) }
                if (originOf(url) == here) return false
                try {
                    startActivity(Intent(Intent.ACTION_VIEW, request.url).addCategory(Intent.CATEGORY_BROWSABLE))
                } catch (_: ActivityNotFoundException) {
                }
                return true
            }

            override fun onPageFinished(view: WebView, url: String) {
                if (loadFailed || current == null || url == "about:blank") return
                handler.removeCallbacks(timeout)
                status.visibility = View.GONE
            }

            override fun onReceivedError(view: WebView, request: WebResourceRequest, err: WebResourceError) {
                if (request.isForMainFrame) fail("Couldn't reach it (${err.description}).")
            }

            override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, response: WebResourceResponse) {
                if (request.isForMainFrame) fail("It answered with error ${response.statusCode}.")
            }
        }
    }

    // ---------- Screens ----------

    private fun open(pc: Pc) {
        current = pc
        prefs.edit().putString("last", originOf(pc.url)).apply()
        actionBar?.title = pc.name
        getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(address.windowToken, 0)
        connect.visibility = View.GONE
        web.visibility = View.VISIBLE
        showStatus("Connecting to ${pc.name}…", "", busy = true)
        load(pc.url, if (pc.pair != null) 4_000 else 10_000, relay = false)
        invalidateOptionsMenu()
        updateBack()
    }

    private fun load(url: String, ms: Long, relay: Boolean) {
        onRelay = relay
        loadFailed = false
        handler.removeCallbacks(timeout)
        handler.postDelayed(timeout, ms)
        web.loadUrl(url)
    }

    private fun fail(reason: String) {
        if (loadFailed) return
        // Not on the PC's network: reach it through the relay page instead.
        val pair = current?.pair
        if (!onRelay && pair != null) {
            web.stopLoading()
            return load(pair, 15_000, relay = true)
        }
        loadFailed = true
        handler.removeCallbacks(timeout)
        showStatus(
            "PC not reachable",
            "$reason Check that OpenPotato is running on ${current?.name} with Phone remote on, " +
                "and that this phone is on the same network.",
            busy = false,
        )
    }

    private fun showStatus(title: String, message: String, busy: Boolean) {
        status.visibility = View.VISIBLE
        findViewById<View>(R.id.status_progress).visibility = if (busy) View.VISIBLE else View.GONE
        findViewById<TextView>(R.id.status_title).text = title
        findViewById<TextView>(R.id.status_message).text = message
        findViewById<View>(R.id.retry).visibility = if (busy) View.GONE else View.VISIBLE
    }

    private fun showConnect() {
        handler.removeCallbacks(timeout)
        web.loadUrl("about:blank") // stop the page polling the PC
        web.visibility = View.GONE
        status.visibility = View.GONE
        connect.visibility = View.VISIBLE
        actionBar?.title = "OpenPotato Remote"
        error.visibility = View.GONE
        address.text.clear()
        findViewById<TextView>(R.id.add_header).text = if (pcs.isEmpty()) "Connect to your PC" else "Add a PC"
        renderPcList()
        invalidateOptionsMenu()
        updateBack()
    }

    private fun renderPcList() {
        val list = findViewById<LinearLayout>(R.id.saved_list)
        list.removeAllViews()
        findViewById<View>(R.id.saved_header).visibility = if (pcs.isEmpty()) View.GONE else View.VISIBLE
        for (pc in pcs) list.addView(pcRow(pc))
    }

    private fun pcRow(pc: Pc): View {
        val dp = resources.displayMetrics.density
        val texts = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(TextView(this@MainActivity).apply {
                text = pc.name
                textSize = 19f
                typeface = resources.getFont(R.font.barlow_semibold)
                setTextColor(getColor(R.color.text))
                setSingleLine()
                ellipsize = TextUtils.TruncateAt.END
            })
            addView(TextView(this@MainActivity).apply {
                text = Uri.parse(pc.url).let { "${it.host}:${if (it.port == -1) 80 else it.port}" }
                textSize = 14f
                setTextColor(getColor(R.color.text2))
                if (pc.pair != null) append("  ·  works away from home")
            })
        }
        val more = ImageButton(this).apply {
            setImageResource(R.drawable.ic_more)
            setBackgroundResource(attr(android.R.attr.selectableItemBackgroundBorderless))
            contentDescription = "Options for ${pc.name}"
            setOnClickListener { manage(pc) }
        }
        // A website card: surface, 1 dp line, 12 dp radius, with space between cards.
        return LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = (72 * dp).toInt()
            setPaddingRelative((16 * dp).toInt(), (10 * dp).toInt(), (4 * dp).toInt(), (10 * dp).toInt())
            setBackgroundResource(R.drawable.card)
            isFocusable = true
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                .apply { bottomMargin = (10 * dp).toInt() }
            addView(texts, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
            addView(more, LinearLayout.LayoutParams((48 * dp).toInt(), (48 * dp).toInt()))
            setOnClickListener { open(pc) }
            setOnLongClickListener { manage(pc); true }
        }
    }

    private fun attr(id: Int) = android.util.TypedValue().also { theme.resolveAttribute(id, it, true) }.resourceId

    private fun manage(pc: Pc) {
        AlertDialog.Builder(this)
            .setTitle(pc.name)
            .setItems(arrayOf("Rename", "Forget")) { _, which -> if (which == 0) rename(pc) else forget(pc) }
            .show()
    }

    private fun rename(pc: Pc) {
        val field = EditText(this).apply {
            setText(pc.name)
            setSingleLine()
            selectAll()
            setBackgroundResource(R.drawable.field)
            val p = (14 * resources.displayMetrics.density).toInt()
            setPadding(p, p, p, p)
            contentDescription = "PC name"
        }
        val box = LinearLayout(this).apply {
            val pad = (24 * resources.displayMetrics.density).toInt()
            setPadding(pad, pad / 2, pad, 0)
            addView(field, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        }
        AlertDialog.Builder(this)
            .setTitle("Rename PC")
            .setView(box)
            .setPositiveButton("Save") { _, _ ->
                pc.name = field.text.toString().trim().ifEmpty { Uri.parse(pc.url).host.orEmpty() }
                savePcs()
                renderPcList()
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    private fun forget(pc: Pc) {
        AlertDialog.Builder(this)
            .setTitle("Forget ${pc.name}?")
            .setMessage("To use it again you'll need to scan its QR code again.")
            .setPositiveButton("Forget") { _, _ ->
                pcs.remove(pc)
                if (current === pc) current = null
                savePcs()
                showConnect()
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    // ---------- Adding a PC ----------

    private fun scan() {
        val options = GmsBarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
        GmsBarcodeScanning.getClient(this, options).startScan()
            .addOnSuccessListener { submit(it.rawValue.orEmpty()) }
            .addOnFailureListener {
                showError("Couldn't start the QR scanner. It needs Google Play services; try again in a minute, or type the address instead.")
            }
    }

    private fun submit(input: String) {
        val r = try {
            parseInput(input)
        } catch (e: IllegalArgumentException) {
            if (connect.visibility != View.VISIBLE) showConnect() // a bad link opened from outside
            showError(e.message.orEmpty())
            return
        }
        val url = r.lanUrl
        // Same PC (host and port) again, e.g. with a new token: update it and keep its name.
        val pc = pcs.firstOrNull { originOf(it.url) == originOf(url) }?.also { it.url = url; it.pair = r.pairUrl ?: it.pair }
            ?: Pc(Uri.parse(url).host.orEmpty(), url, r.pairUrl).also(pcs::add)
        savePcs()
        open(pc)
    }

    private fun showError(message: String) {
        error.text = message
        error.visibility = View.VISIBLE
    }

    // ---------- Storage ----------

    private fun loadPcs() {
        val arr = runCatching { JSONArray(prefs.getString("pcs", "[]")) }.getOrDefault(JSONArray())
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            pcs += Pc(o.optString("name"), o.optString("url"), o.optString("pair").ifEmpty { null })
        }
    }

    private fun savePcs() {
        val arr = JSONArray()
        for (pc in pcs) arr.put(JSONObject().put("name", pc.name).put("url", pc.url).put("pair", pc.pair ?: ""))
        prefs.edit().putString("pcs", arr.toString()).apply()
    }

    // ---------- Menu: switch PC ----------

    override fun onCreateOptionsMenu(menu: Menu): Boolean {
        if (connect.visibility == View.VISIBLE) return false
        pcs.forEachIndexed { i, pc -> menu.add(GROUP_PCS, i, i, pc.name).isChecked = pc === current }
        menu.setGroupCheckable(GROUP_PCS, true, true)
        menu.add(Menu.NONE, ID_RELOAD, 100, "Reload")
        menu.add(Menu.NONE, ID_MANAGE, 101, "Add or manage PCs")
        return true
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        when {
            item.groupId == GROUP_PCS -> pcs.getOrNull(item.itemId)?.let(::open)
            item.itemId == ID_RELOAD -> current?.let(::open)
            item.itemId == ID_MANAGE -> showConnect()
            else -> return super.onOptionsItemSelected(item)
        }
        return true
    }

    // ---------- Back: from the PC list, return to the PC that was open ----------

    private fun canReturn() = connect.visibility == View.VISIBLE && current != null

    private fun updateBack() {
        if (Build.VERSION.SDK_INT < 33) return
        val want = canReturn()
        val cb = backCallback as OnBackInvokedCallback?
        if (want && cb == null) {
            backCallback = OnBackInvokedCallback { current?.let(::open) }
                .also { onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, it) }
        } else if (!want && cb != null) {
            onBackInvokedDispatcher.unregisterOnBackInvokedCallback(cb)
            backCallback = null
        }
    }

    @Deprecated("Used below API 33 only")
    override fun onBackPressed() {
        if (canReturn()) current?.let(::open) else @Suppress("DEPRECATION") super.onBackPressed()
    }

    // ---------- Lifecycle ----------

    override fun onResume() {
        super.onResume()
        web.onResume()
    }

    override fun onPause() {
        web.onPause()
        super.onPause()
    }

    override fun onDestroy() {
        handler.removeCallbacks(timeout)
        web.destroy()
        super.onDestroy()
    }

    private companion object {
        const val GROUP_PCS = 1
        const val ID_RELOAD = 10_000
        const val ID_MANAGE = 10_001
    }
}
