# bead: an XS build alone at a small -j gets make -jN from the free build slots and must
# not wait for a slot it already took (it hung: all the slots went to -jN, none left for
# the step itself)
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();

for my $j (2, 3) {
    my $app = cli(clean => 1);
    $app->cmd($^X, "-e", q{alarm shift; exec @ARGV or die $!}, "120", $bead, "cpm", "install", "-w", $j, "-L", "lib", "Clone");
    is $app->exit_code, 0, "-j$j: Clone builds (killed by SIGALRM means it hung)";
    $app->cmd_ok("perl", "-Ilib/lib/perl5", "-MClone", "-e", "1");
}

done_testing;
