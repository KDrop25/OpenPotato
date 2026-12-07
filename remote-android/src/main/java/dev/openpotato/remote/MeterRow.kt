package dev.openpotato.remote

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.util.AttributeSet
import android.view.View
import kotlin.math.sin

/**
 * The website's segmented level meters (site/assets/style.css .meter), small: shown while connecting.
 * Teal segments, warm above 76 %, unlit segments in meter_off. Holds still when animations are off.
 */
class MeterRow(context: Context, attrs: AttributeSet?) : View(context, attrs) {
    private val dp = resources.displayMetrics.density
    private val seg = 5 * dp
    private val gap = 2 * dp
    private val bars = 4
    private val lit = Paint().apply { color = context.getColor(R.color.accent) }
    private val hot = Paint().apply { color = context.getColor(R.color.warm) }
    private val off = Paint().apply { color = context.getColor(R.color.meter_off) }
    private var t = 0f
    private val anim = ValueAnimator.ofFloat(0f, (2 * Math.PI).toFloat()).apply {
        duration = 1600
        repeatCount = ValueAnimator.INFINITE
        addUpdateListener { t = it.animatedValue as Float; invalidate() }
    }

    private fun level(i: Int): Float =
        if (!ValueAnimator.areAnimatorsEnabled()) floatArrayOf(.55f, .8f, .45f, .65f)[i]
        else .5f + .32f * sin(t * (1 + i * .35f) + i * 1.7f)

    override fun onDraw(canvas: Canvas) {
        val w = (width - gap * 3 * (bars - 1)) / bars
        val n = ((height + gap) / (seg + gap)).toInt()
        for (b in 0 until bars) {
            val x = b * (w + gap * 3)
            val on = (level(b) * n).toInt()
            for (s in 0 until n) {
                val bottom = height - s * (seg + gap)
                val p = when { s >= on -> off; s >= n * .76f -> hot; else -> lit }
                canvas.drawRoundRect(x, bottom - seg, x + w, bottom, dp, dp, p)
            }
        }
    }

    override fun onVisibilityAggregated(isVisible: Boolean) {
        super.onVisibilityAggregated(isVisible)
        if (isVisible && ValueAnimator.areAnimatorsEnabled()) anim.start() else anim.cancel()
    }

    override fun onDetachedFromWindow() {
        anim.cancel()
        super.onDetachedFromWindow()
    }
}
