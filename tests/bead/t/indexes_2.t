# bead: the second half of indexes.t's subtests, as a file of its own so prove -j runs the
# halves side by side (see indexes.t)
our $INDEXES_HALF = 2;
do './t/indexes.t' or die $@ || "t/indexes.t: $!";
