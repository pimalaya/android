-- Whether a collection holds a live body its source has not got: a create
-- never pushed (the destination of a move included) or an edit. A roster
-- that no longer lists the collection keeps it until that body has left.
SELECT EXISTS (SELECT 1 FROM items i
               WHERE i.collection = :collection
                 AND i.deleted = 0 AND i.retained_at IS NULL
                 AND NOT EXISTS (SELECT 1 FROM bindings b
                                 WHERE b.item = i.id AND b.source = :source
                                   AND b.base_present = 1
                                   AND (i.object IS NULL OR b.base_object IS NULL
                                        OR b.base_object = i.object))) AS holds;
