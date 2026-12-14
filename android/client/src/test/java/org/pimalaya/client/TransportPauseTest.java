package org.pimalaya.client;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

import org.junit.After;
import org.junit.Test;

/**
 * A stop cuts a throttled server's wait short.
 *
 * <p>The bridge waits out a throttled server through {@link Transport#pause};
 * the app stops a sync by interrupting its thread (the job's stop, the app
 * closing) or by {@link Transport#stopWaits}. What the bridge does with a wait
 * cut short (the answer handed back unsent) is its own unit test
 * (rust/src/client/throttle.rs).
 */
public class TransportPauseTest {
    /** A throttled server's wait, far longer than a test may take. */
    private static final long LONG_MS = 20_000;

    @After
    public void tearDown() {
        Transport.allowWaits();
        Thread.interrupted();
    }

    /** Runs a long pause on its own thread: whether it ran out, and how long. */
    private static final class Pausing extends Thread {
        final CountDownLatch started = new CountDownLatch(1);
        final AtomicBoolean ranOut = new AtomicBoolean(true);
        final AtomicBoolean interruptKept = new AtomicBoolean();
        final AtomicLong waitedMs = new AtomicLong();

        @Override
        public void run() {
            try (Transport transport = new Transport()) {
                long begun = System.nanoTime();
                started.countDown();
                ranOut.set(transport.pause(LONG_MS));
                waitedMs.set((System.nanoTime() - begun) / 1_000_000);
                interruptKept.set(Thread.currentThread().isInterrupted());
            }
        }
    }

    /** The app closing interrupts the thread waiting. */
    @Test
    public void anInterruptCutsAThrottledWaitShort() throws Exception {
        Pausing pausing = new Pausing();
        pausing.start();
        assertTrue(pausing.started.await(5, TimeUnit.SECONDS));
        Thread.sleep(50);
        pausing.interrupt();
        pausing.join(10_000);

        assertFalse("the wait did not run out", pausing.ranOut.get());
        assertTrue("waited " + pausing.waitedMs.get() + " ms", pausing.waitedMs.get() < 10_000);
        assertTrue("the stop is kept for the caller", pausing.interruptKept.get());
    }

    /**
     * The background job told to stop cuts the waits of every thread, until
     * its run ends.
     */
    @Test
    public void aStoppedJobCutsAThrottledWaitShort() throws Exception {
        Pausing pausing = new Pausing();
        pausing.start();
        assertTrue(pausing.started.await(5, TimeUnit.SECONDS));
        Thread.sleep(50);
        Transport.stopWaits();
        pausing.join(10_000);

        assertFalse("the wait did not run out", pausing.ranOut.get());
        assertTrue("waited " + pausing.waitedMs.get() + " ms", pausing.waitedMs.get() < 10_000);

        try (Transport transport = new Transport()) {
            assertFalse("a wait asked while stopped ends at once", transport.pause(LONG_MS));
        }

        Transport.allowWaits();
        try (Transport transport = new Transport()) {
            long begun = System.nanoTime();
            assertTrue("waits run again", transport.pause(50));
            assertTrue((System.nanoTime() - begun) / 1_000_000 >= 50);
        }
    }
}
