# caravan: part 2 of indexes.t's subtests, as a file of its own so prove -j runs the parts
# side by side (see indexes.t)
our $INDEXES_PART = 2;
do './t/indexes.t' or die $@ || "t/indexes.t: $!";
