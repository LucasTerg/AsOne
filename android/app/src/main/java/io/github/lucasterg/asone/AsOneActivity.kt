package io.github.lucasterg.asone

import android.content.ClipboardManager
import android.content.res.Configuration
import android.graphics.Color
import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.text.InputType
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.EditText
import android.widget.FrameLayout
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AlertDialog
import androidx.core.content.IntentCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import com.google.androidgamesdk.GameActivity
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicLong

/**
 * Powłoka AsOne na Androida. Interfejs rysuje Rust (egui + wgpu w libasone_app.so);
 * Kotlin dostarcza to, czego natywna aktywność nie ma: marginesy pasków systemowych,
 * okno wyboru zdjęć, „Udostępnij → AsOne”, schowek, klawiaturę (okno edycji tekstu) i zapis do Galerii.
 *
 * Metody publiczne wywołuje Rust przez JNI (`apps/asone/src/android.rs`) – z dowolnego wątku.
 */
class AsOneActivity : GameActivity() {

    private var lastInsets = intArrayOf(-1, -1, -1, -1)

    private val openImages =
        registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
            // Odczyt poza wątkiem UI – zdjęcia mogą mieć po kilkanaście MB.
            reader.execute { readPicked(uris) }
        }

    private val openFolder =
        registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { tree ->
            // Odczyt poza wątkiem UI – w folderze może być wiele dużych zdjęć.
            if (tree != null) reader.execute { readFolder(tree) }
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        // Rysujemy na całym ekranie; Rust odsuwa interfejs o marginesy z nativeOnInsets.
        WindowCompat.setDecorFitsSystemWindows(window, false)
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            // Przed Androidem 15 paski mają własne tło – przezroczyste, pod spodem kolor belki z Rusta.
            @Suppress("DEPRECATION")
            window.statusBarColor = Color.TRANSPARENT
            @Suppress("DEPRECATION")
            window.navigationBarColor = Color.TRANSPARENT
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val attrs = window.attributes
            attrs.layoutInDisplayCutoutMode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            } else {
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
            window.attributes = attrs
        }
        super.onCreate(savedInstanceState)
        installInsetsListener()
        // Uruchomienie z „Udostępnij”. Po odtworzeniu aktywności (savedInstanceState) to samo
        // zgłoszenie wróciłoby drugi raz – zdjęcia byłyby na liście podwójnie.
        if (savedInstanceState == null) handleShare(intent)
    }

    // launchMode="singleTask": przy działającym AsOne kolejne „Udostępnij” (przez ShareActivity) trafia tutaj.
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleShare(intent)
    }

    private fun installInsetsListener() {
        val host: View = window.decorView.findViewById<ViewGroup>(android.R.id.content) ?: window.decorView
        ViewCompat.setOnApplyWindowInsetsListener(host) { view, insets ->
            sendInsets(insets)
            ViewCompat.onApplyWindowInsets(view, insets)
        }
        ViewCompat.requestApplyInsets(host)
        // Na wypadek, gdyby pierwsze rozesłanie marginesów minęło nasz widok – po ułożeniu okna.
        host.post { pushRootInsets() }
    }

    // Marginesy zmieniają się przy obrocie, trybie wielu okien, zmianie wyświetlacza – odświeżamy.
    override fun onResume() {
        super.onResume()
        window.decorView.post { pushRootInsets() }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        window.decorView.post { pushRootInsets() }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) window.decorView.post { pushRootInsets() }
    }

    override fun onMultiWindowModeChanged(isInMultiWindowMode: Boolean, newConfig: Configuration) {
        super.onMultiWindowModeChanged(isInMultiWindowMode, newConfig)
        window.decorView.post { pushRootInsets() }
    }

    private fun pushRootInsets() {
        ViewCompat.getRootWindowInsets(window.decorView)?.let { sendInsets(it) }
    }

    /** Paski systemowe + wycięcie aparatu → Rust (tylko gdy się zmieniły). */
    private fun sendInsets(insets: WindowInsetsCompat) {
        val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
        val now = intArrayOf(bars.left, bars.top, bars.right, bars.bottom)
        if (!now.contentEquals(lastInsets)) {
            lastInsets = now
            nativeOnInsets(bars.left, bars.top, bars.right, bars.bottom)
        }
    }

    // ---- Wywoływane z Rusta ----------------------------------------------------------------

    /** Systemowe okno wyboru zdjęć (Galeria, Pliki, Dysk…), kilka naraz. */
    fun pickImages() {
        runOnUiThread { openImages.launch(arrayOf("image/*")) }
    }

    /** Systemowe okno wyboru folderu – wczytuje z niego wszystkie obrazy (bez podfolderów). */
    fun pickFolder() {
        runOnUiThread { openFolder.launch(null) }
    }

    /** Tekst ze schowka – odpowiedź przez [nativeOnClipboardText]. */
    fun requestClipboardText() {
        runOnUiThread {
            val clipboard = getSystemService(ClipboardManager::class.java)
            val clip = clipboard?.primaryClip
            val text = if (clip != null && clip.itemCount > 0) {
                clip.getItemAt(0).coerceToText(this)?.toString() ?: ""
            } else {
                ""
            }
            nativeOnClipboardText(text)
        }
    }

    /**
     * Okno edycji tekstu z klawiaturą systemową – odpowiedź przez [nativeOnTextEntered].
     * `secret`: klucz API – bez podpowiedzi i autokorekty (klawiatura nie zmienia znaków).
     */
    fun editText(title: String, current: String, secret: Boolean) {
        runOnUiThread {
            val input = EditText(this).apply {
                setText(current)
                setSelection(current.length)
                inputType = if (secret) {
                    InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or
                        InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                } else {
                    InputType.TYPE_CLASS_TEXT
                }
                isSingleLine = true
            }
            val pad = (20 * resources.displayMetrics.density).toInt()
            val box = FrameLayout(this).apply {
                setPadding(pad, pad / 2, pad, 0)
                addView(input)
            }
            val dialog = AlertDialog.Builder(this)
                .setTitle(title)
                .setView(box)
                .setPositiveButton(android.R.string.ok) { _, _ -> nativeOnTextEntered(input.text.toString()) }
                .setNegativeButton(android.R.string.cancel, null)
                .create()
            dialog.window?.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE)
            dialog.show()
            input.requestFocus()
        }
    }

    /** Ciemne ikony paska stanu na jasnym motywie (`light`), jasne na ciemnym. */
    fun setLightSystemBars(light: Boolean) {
        runOnUiThread {
            WindowCompat.getInsetsController(window, window.decorView).apply {
                isAppearanceLightStatusBars = light
                isAppearanceLightNavigationBars = light
            }
        }
    }

    /**
     * Zapis zdjęcia (JPG, PNG albo WebP – typ po rozszerzeniu nazwy) do Galerii: Pictures/AsOne
     * (MediaStore, bez uprawnień). Plik AsOne o tej samej nazwie jest nadpisywany. Zwraca miejsce zapisu albo `null` przy błędzie. Wołane z wątku eksportu.
     */
    private fun imageMime(name: String): String = when (name.substringAfterLast('.').lowercase()) {
        "png" -> "image/png"
        "webp" -> "image/webp"
        else -> "image/jpeg"
    }

    fun saveImage(name: String, bytes: ByteArray): String? = try {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val dir = Environment.DIRECTORY_PICTURES + "/AsOne/"
            val collection = MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
            val existing = contentResolver.query(
                collection,
                arrayOf(MediaStore.Images.Media._ID),
                "${MediaStore.Images.Media.DISPLAY_NAME}=? AND ${MediaStore.Images.Media.RELATIVE_PATH}=?",
                arrayOf(name, dir),
                null,
            )?.use { c -> if (c.moveToFirst()) ContentUris.withAppendedId(collection, c.getLong(0)) else null }
            val uri = existing ?: contentResolver.insert(collection, ContentValues().apply {
                put(MediaStore.Images.Media.DISPLAY_NAME, name)
                put(MediaStore.Images.Media.MIME_TYPE, imageMime(name))
                put(MediaStore.Images.Media.RELATIVE_PATH, dir)
                put(MediaStore.Images.Media.IS_PENDING, 1)
            })
            if (uri == null) {
                null
            } else {
                contentResolver.openOutputStream(uri, "wt")?.use { it.write(bytes) } ?: error("brak strumienia")
                if (existing == null) {
                    contentResolver.update(uri, ContentValues().apply { put(MediaStore.Images.Media.IS_PENDING, 0) }, null, null)
                }
                "Pictures/AsOne/$name"
            }
        } else {
            // Android 8–9: katalog aplikacji (bez uprawnień do całej pamięci).
            val dir = File(getExternalFilesDir(Environment.DIRECTORY_PICTURES), "AsOne").apply { mkdirs() }
            File(dir, name).writeBytes(bytes)
            "${dir.path}/$name"
        }
    } catch (e: Exception) {
        null
    }

    // ---- Pomocnicze ------------------------------------------------------------------------

    /**
     * „Udostępnij → AsOne” (z przeglądarki, Galerii, komunikatora): zdjęcia – jedno albo kilka –
     * i tekst, czyli nazwa produktu zaznaczona na stronie. Co zrobić z tekstem, decyduje Rust.
     */
    private fun handleShare(intent: Intent?) {
        val action = intent?.action ?: return
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return
        val (uris, text) = try {
            // Tylko zgłoszenia przekazane przez ShareActivity (bez flag nadawcy) – inna aplikacja może
            // wskazać tę aktywność wprost, z pominięciem pośrednika.
            if (intent.getStringExtra(ShareActivity.EXTRA_FORWARD) != ShareActivity.FORWARD_TOKEN) return
            sharedUris(intent, action) to (intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString() ?: "")
        } catch (e: Exception) {
            return // nieczytelne dodatki zgłoszenia od innej aplikacji
        }
        // Odczyt poza wątkiem UI – jak przy wyborze zdjęć.
        reader.execute { readShared(uris, text) }
    }

    private fun sharedUris(intent: Intent, action: String): List<Uri> {
        val uris = mutableListOf<Uri?>()
        if (action == Intent.ACTION_SEND_MULTIPLE) {
            IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)?.let { uris += it }
        } else {
            IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)?.let { uris += it }
        }
        // Część aplikacji podaje zdjęcia tylko w ClipData.
        if (uris.isEmpty()) {
            intent.clipData?.let { clip ->
                for (i in 0 until clip.itemCount) clip.getItemAt(i).uri?.let { uris += it }
            }
        }
        return uris.filterNotNull().distinct()
    }

    /**
     * „Udostępnij” to wejście dla dowolnej aplikacji, więc z limitami: najwyżej [SHARE_MAX_IMAGES] zdjęć,
     * [SHARE_MAX_IMAGE_BYTES] na zdjęcie i [SHARE_MAX_TOTAL_BYTES] łącznie – liczą się wszystkie odczytane
     * bajty, także pliku odrzuconego jako za duży. Po wyczerpaniu limitu albo po zawieszonym odczycie
     * reszta liczy się jako nieodczytana.
     */
    private fun readShared(uris: List<Uri>, text: String) {
        val budget = AtomicLong(SHARE_MAX_TOTAL_BYTES)
        var ok = 0
        for (uri in uris.take(SHARE_MAX_IMAGES)) {
            if (budget.get() <= 0) break
            // Tylko content:// (dostawca treści nadawcy). Adres file:// AsOne otwierałby ze swoimi
            // uprawnieniami – także własne prywatne pliki, które wskazałaby inna aplikacja. Taki adres
            // liczy się jako nieodczytany: nazwa z tekstu nie zmieni się, gdy nie wczytano żadnego zdjęcia.
            if (uri.scheme != ContentResolver.SCHEME_CONTENT) continue
            val result = fetchAndSend(uri, requireImage = true, maxBytes = SHARE_MAX_IMAGE_BYTES, budget = budget)
            if (result == Read.OK) ok++
            if (result == Read.STALLED) break
        }
        nativeOnShared(text, uris.size, ok, uris.size - ok)
    }

    private fun readPicked(uris: List<Uri>) {
        var ok = 0
        for (uri in uris) {
            val result = fetchAndSend(uri, requireImage = false)
            if (result == Read.OK) ok++
            if (result == Read.STALLED) break
        }
        nativeOnPickFinished(ok, uris.size - ok)
    }

    private fun readFolder(tree: Uri) {
        // Lista plików też pochodzi od dostawcy treści – z tym samym limitem czasu.
        val listed = withReadTimeout { listFolderImages(tree) }
        if (listed !is Timed.Done) {
            nativeOnPickFinished(0, 1)
            return
        }
        val items = listed.value
        var ok = 0
        for ((name, uri) in items) {
            val result = fetchAndSend(uri, requireImage = false, name = name)
            if (result == Read.OK) ok++
            if (result == Read.STALLED) break
        }
        nativeOnPickFinished(ok, items.size - ok)
    }

    /** Obrazy z folderu (bez podfolderów), według nazwy. */
    private fun listFolderImages(tree: Uri): List<Pair<String, Uri>> {
        val items = mutableListOf<Pair<String, Uri>>()
        val parent = DocumentsContract.getTreeDocumentId(tree)
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, parent)
        val columns = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
        )
        contentResolver.query(children, columns, null, null, null)?.use { c ->
            while (c.moveToNext()) {
                val mime = c.getString(2) ?: continue
                if (!mime.startsWith("image/")) continue
                items += (c.getString(1) ?: "zdjecie.jpg") to DocumentsContract.buildDocumentUriUsingTree(tree, c.getString(0))
            }
        }
        return items.sortedBy { it.first.lowercase() }
    }

    private enum class Read { OK, FAILED, STALLED }

    /**
     * Jedno zdjęcie od dostawcy treści → Rust ([nativeOnImagePicked]). Odczyt idzie w osobnym wątku
     * z limitem czasu ([withReadTimeout]), a do Rusta wysyła zawsze wątek [reader]: zdjęcie porzuconego
     * odczytu nie trafi do następnego. `requireImage`: plik innego typu (np. film) pomijany bez czytania;
     * `maxBytes`, `budget`: limity bajtów ([readLimited]).
     */
    private fun fetchAndSend(
        uri: Uri,
        requireImage: Boolean,
        name: String? = null,
        maxBytes: Long = Long.MAX_VALUE,
        budget: AtomicLong? = null,
    ): Read {
        val read = withReadTimeout {
            if (requireImage) {
                val type = contentResolver.getType(uri)
                if (type != null && !type.startsWith("image/")) error("nie zdjęcie: $type")
            }
            val fileName = name ?: displayName(uri) ?: uri.lastPathSegment ?: "zdjecie.jpg"
            val bytes = contentResolver.openInputStream(uri)?.use { readLimited(it, maxBytes, budget) } ?: error("brak danych")
            fileName to bytes
        }
        return when (read) {
            is Timed.Done -> {
                nativeOnImagePicked(read.value.first, read.value.second)
                Read.OK
            }
            Timed.Failed -> Read.FAILED
            Timed.TimedOut -> Read.STALLED
        }
    }

    private sealed interface Timed<out T> {
        data class Done<T>(val value: T) : Timed<T>
        object Failed : Timed<Nothing>
        object TimedOut : Timed<Nothing>
    }

    /**
     * `block` w osobnym wątku, najwyżej [READ_TIMEOUT_MS]. Dostawca treści (np. plik w chmurze) może
     * przestać wysyłać dane bez błędu – wtedy odczyt jest porzucany, a kolejka [reader] idzie dalej.
     */
    private fun <T> withReadTimeout(block: () -> T): Timed<T> {
        val task = fetchers.submit(Callable { block() })
        return try {
            Timed.Done(task.get(READ_TIMEOUT_MS, TimeUnit.MILLISECONDS))
        } catch (e: TimeoutException) {
            task.cancel(true)
            Timed.TimedOut
        } catch (e: Exception) {
            Timed.Failed
        }
    }

    /**
     * Cały strumień, najwyżej `maxBytes`. `budget` (łączny limit kilku plików) zmniejsza się o każdy
     * odczytany kawałek – także pliku, który potem okaże się za duży. Po przekroczeniu któregoś limitu
     * odczyt kończy się błędem, bez czytania reszty.
     */
    private fun readLimited(input: InputStream, maxBytes: Long, budget: AtomicLong?): ByteArray {
        if (maxBytes == Long.MAX_VALUE && budget == null) return input.readBytes()
        val out = ByteArrayOutputStream()
        val buf = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val n = input.read(buf)
            if (n < 0) break
            total += n
            val left = budget?.addAndGet(-n.toLong()) ?: Long.MAX_VALUE
            if (total > maxBytes || left < 0) error("plik ponad limit")
            out.write(buf, 0, n)
        }
        return out.toByteArray()
    }

    private fun displayName(uri: Uri): String? =
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }

    companion object {
        /**
         * Odczyty zdjęć (wybór zdjęć, folder, „Udostępnij”) – po kolei, w jednym wątku. Rust zbiera
         * zdjęcia z [nativeOnImagePicked] do zakończenia odczytu ([nativeOnPickFinished] albo
         * [nativeOnShared]); dwa odczyty naraz pomieszałyby zdjęcia między sobą.
         */
        private val reader = Executors.newSingleThreadExecutor()

        /** Wątki pojedynczych odczytów (zob. [withReadTimeout]); zawieszony zostaje porzucony. */
        private val fetchers = Executors.newCachedThreadPool { task -> Thread(task, "AsOne-odczyt").apply { isDaemon = true } }

        /** Najdłuższy odczyt jednego zdjęcia albo listy plików folderu. */
        private const val READ_TIMEOUT_MS = 120_000L

        private const val SHARE_MAX_IMAGES = 100
        private const val SHARE_MAX_IMAGE_BYTES = 128L * 1024 * 1024
        private const val SHARE_MAX_TOTAL_BYTES = 512L * 1024 * 1024
    }

    // ---- Rust (apps/asone/src/android.rs) ----------------------------------------------------

    private external fun nativeOnInsets(left: Int, top: Int, right: Int, bottom: Int)
    private external fun nativeOnImagePicked(name: String, bytes: ByteArray)
    private external fun nativeOnPickFinished(ok: Int, failed: Int)
    private external fun nativeOnShared(text: String, given: Int, ok: Int, failed: Int)
    private external fun nativeOnClipboardText(text: String)
    private external fun nativeOnTextEntered(text: String)
}
