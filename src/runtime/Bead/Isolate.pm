package Bead::Isolate;
# Loaded by `bead exec` through PERL5OPT. The project's modules come from PERL5LIB (its
# artifacts in the artifact repository) and perl's core library; site_perl, where globally installed
# modules live, and the vendor dirs, where an OS packages them, are taken off @INC so nothing
# outside the snapshot can be loaded by accident.
# bead puts the directories to hide in BEAD_HIDE_INC, so this needs no Config.pm.
my $sep = $^O eq 'MSWin32' ? ';' : ':';
my %hide = map { $_ => 1 } split /$sep/, $ENV{BEAD_HIDE_INC} || '';
@INC = grep { ref || !$hide{$_} } @INC;
1;
