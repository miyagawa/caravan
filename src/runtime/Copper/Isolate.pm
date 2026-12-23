package Copper::Isolate;
# Loaded by `copper exec` through PERL5OPT. The project's modules come from PERL5LIB (its
# artifacts in the store) and perl's core library; site_perl, where globally installed
# modules live, is taken off @INC so nothing outside the snapshot can be loaded by accident.
# copper puts the directories to hide in COPPER_HIDE_INC, so this needs no Config.pm.
my %hide = map { $_ => 1 } split /:/, $ENV{COPPER_HIDE_INC} || '';
@INC = grep { ref || !$hide{$_} } @INC;
1;
