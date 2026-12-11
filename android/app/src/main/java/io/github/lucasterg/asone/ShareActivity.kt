package io.github.lucasterg.asone

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import java.util.UUID

/**
 * „Udostępnij → AsOne”: przekazuje zgłoszenie do [AsOneActivity] i od razu się zamyka (bez okna).
 *
 * Część aplikacji (np. Pliki) udostępnia z flagą `FLAG_ACTIVITY_CLEAR_TASK`. Skierowana wprost do
 * AsOneActivity zamknęłaby działające okno i otworzyła nowe, a natywna część (Rust, winit) nie
 * odtwarza się w tym samym procesie – zostawał szary ekran. Tutaj flagi nadawcy dotyczą tylko tej
 * aktywności, a do AsOne idzie zwykłe zgłoszenie: nowe okno albo `onNewIntent` w otwartym.
 */
class ShareActivity : Activity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val forward = Intent(intent).apply {
            setClass(this@ShareActivity, AsOneActivity::class.java)
            // Bez flag nadawcy (CLEAR_TASK, MULTIPLE_TASK, NEW_DOCUMENT…). Dostęp do zdjęć (content://)
            // przechodzi dalej razem z ClipData – EXTRA_STREAM system przenosi do niej sam.
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION
            putExtra(EXTRA_FORWARD, FORWARD_TOKEN)
        }
        startActivity(forward)
        finish()
    }

    companion object {
        /** Znacznik zgłoszenia przekazanego przez tę aktywność – losowy w każdym procesie AsOne. */
        internal val FORWARD_TOKEN: String = UUID.randomUUID().toString()
        internal const val EXTRA_FORWARD = "io.github.lucasterg.asone.extra.FORWARD"
    }
}
