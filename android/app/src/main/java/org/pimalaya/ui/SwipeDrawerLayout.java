package org.pimalaya.ui;

import android.annotation.SuppressLint;
import android.content.Context;
import android.util.AttributeSet;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;
import androidx.core.view.GravityCompat;
import androidx.drawerlayout.widget.DrawerLayout;
import java.util.function.BooleanSupplier;

/** Full-content opening, with direction locked before DrawerLayout takes the gesture. */
public final class SwipeDrawerLayout extends DrawerLayout {
    private enum Gesture {
        NATIVE,
        WAITING,
        DRAGGING,
        BLOCKED
    }

    private final int touchSlop;
    private BooleanSupplier canOpen = () -> false;
    private Runnable beforeOpening = () -> {};
    private Gesture gesture = Gesture.NATIVE;
    private float downX;
    private float downY;
    private float edgeOffset;
    private MotionEvent down;

    public SwipeDrawerLayout(Context context, AttributeSet attrs) {
        super(context, attrs);
        touchSlop = ViewConfiguration.get(context).getScaledTouchSlop();
    }

    /** The host decides which screens offer full-content opening, and refreshes before a drag. */
    public void setSwipeOpening(BooleanSupplier allowed, Runnable prepare) {
        canOpen = allowed;
        beforeOpening = prepare;
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            resetGesture();
            downX = event.getX();
            downY = event.getY();
            if (canOpen.getAsBoolean()
                    && !isDrawerVisible(GravityCompat.START)
                    && getDrawerLockMode(GravityCompat.START) == LOCK_MODE_UNLOCKED) {
                gesture = Gesture.WAITING;
                down = MotionEvent.obtain(event);
                edgeOffset =
                        (getLayoutDirection() == LAYOUT_DIRECTION_RTL ? getWidth() - 1 : 0) - downX;
            }
        } else if (action == MotionEvent.ACTION_MOVE && gesture == Gesture.WAITING) {
            float dx = event.getX() - downX;
            float dy = event.getY() - downY;
            if (Math.max(Math.abs(dx), Math.abs(dy)) > touchSlop) {
                boolean towardDrawer =
                        getLayoutDirection() == LAYOUT_DIRECTION_RTL ? dx < 0 : dx > 0;
                if (Math.abs(dx) > 1.5f * Math.abs(dy)
                        && towardDrawer
                        && canOpen.getAsBoolean()
                        && !canChildScrollHorizontally(
                                this, false, dx > 0 ? -1 : 1, downX, downY)) {
                    beforeOpening.run();
                    gesture = Gesture.DRAGGING;
                    drawerEvent(down, true);
                    drawerEvent(event, true);
                } else {
                    gesture = Gesture.BLOCKED;
                }
            }
        } else if (action == MotionEvent.ACTION_POINTER_DOWN) {
            if (gesture == Gesture.DRAGGING) {
                MotionEvent cancel = MotionEvent.obtain(event);
                cancel.setAction(MotionEvent.ACTION_CANCEL);
                drawerEvent(cancel, false);
                cancel.recycle();
                closeDrawer(GravityCompat.START);
                gesture = Gesture.BLOCKED;
            } else if (gesture == Gesture.WAITING) {
                gesture = Gesture.BLOCKED;
            }
        }

        boolean cancelledDrag = action == MotionEvent.ACTION_CANCEL && gesture == Gesture.DRAGGING;
        boolean handled = super.dispatchTouchEvent(event);
        if (cancelledDrag) {
            closeDrawer(GravityCompat.START);
        }
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            resetGesture();
        }
        return handled;
    }

    @Override
    public boolean onInterceptTouchEvent(MotionEvent event) {
        if (gesture == Gesture.WAITING || gesture == Gesture.BLOCKED) {
            return false;
        }
        if (gesture == Gesture.DRAGGING) {
            return true;
        }
        return super.onInterceptTouchEvent(event);
    }

    // DrawerLayout supplies accessible dismissal; content clicks remain with its children.
    @SuppressLint("ClickableViewAccessibility")
    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (gesture == Gesture.DRAGGING) {
            return drawerEvent(event, false);
        }
        if (gesture == Gesture.WAITING || gesture == Gesture.BLOCKED) {
            return true;
        }
        return super.onTouchEvent(event);
    }

    @Override
    public void requestDisallowInterceptTouchEvent(boolean disallow) {
        if (disallow && gesture == Gesture.WAITING) {
            gesture = Gesture.BLOCKED;
        }
        super.requestDisallowInterceptTouchEvent(disallow);
    }

    /** Closed drawers capture only at an edge; remap their events, not the children's. */
    private boolean drawerEvent(MotionEvent event, boolean intercept) {
        event.offsetLocation(edgeOffset, 0);
        try {
            return intercept ? super.onInterceptTouchEvent(event) : super.onTouchEvent(event);
        } finally {
            event.offsetLocation(-edgeOffset, 0);
        }
    }

    /** Whether a visible descendant under (x, y) can scroll horizontally in {@code direction}. */
    private static boolean canChildScrollHorizontally(
            View view, boolean checkSelf, int direction, float x, float y) {
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            int scrollX = view.getScrollX();
            int scrollY = view.getScrollY();
            for (int index = group.getChildCount() - 1; index >= 0; index--) {
                View child = group.getChildAt(index);
                if (child.getVisibility() != VISIBLE) {
                    continue;
                }
                float childX = x + scrollX - child.getLeft() - child.getTranslationX();
                float childY = y + scrollY - child.getTop() - child.getTranslationY();
                if (childX >= 0
                        && childX < child.getWidth()
                        && childY >= 0
                        && childY < child.getHeight()
                        && canChildScrollHorizontally(child, true, direction, childX, childY)) {
                    return true;
                }
            }
        }
        return checkSelf && view.canScrollHorizontally(direction);
    }

    private void resetGesture() {
        if (down != null) {
            down.recycle();
            down = null;
        }
        gesture = Gesture.NATIVE;
    }

    @Override
    protected void onDetachedFromWindow() {
        resetGesture();
        super.onDetachedFromWindow();
    }
}
