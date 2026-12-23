# copper: an XS build alone at a small -j gets make -jN from the free build slots and must
# not wait for a slot it already took (it hung: all the slots went to -jN, none left for
# the step itself)
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();
my $copper = Copper::XT::copper_bin();

for my $j (2, 3) {
    my $app = cli(clean => 1);
    $app->cmd("timeout", "120", $copper, "install", "-j$j", "-L", "lib", "Clone");
    is $app->exit_code, 0, "-j$j: Clone builds (124 means it hung)";
    $app->cmd_ok("perl", "-Ilib/lib/perl5", "-MClone", "-e", "1");
}

done_testing;
