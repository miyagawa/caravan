# bead: BEAD_NO_PERL_DOWNLOAD=1 makes a missing pinned perl an error instead of a download
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->write_file('.perl-version', "5.6.2\n");

{
    local $ENV{BEAD_NO_PERL_DOWNLOAD} = 1;
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "install fails";
    like $app->stderr, qr/perl 5\.6\.2 isn't installed and BEAD_NO_PERL_DOWNLOAD is set/, "and says why";
    unlike $app->stderr, qr/installing it/, "without trying a download";
}

done_testing;
