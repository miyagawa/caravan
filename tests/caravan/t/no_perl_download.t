# caravan: CARAVAN_NO_PERL_DOWNLOAD=1 makes a missing pinned perl an error instead of a download
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->write_file('.perl-version', "5.6.2\n");

{
    local $ENV{CARAVAN_NO_PERL_DOWNLOAD} = 1;
    $app->run("install");
    isnt $app->exit_code, 0, "install fails";
    like $app->stderr, qr/perl 5\.6\.2 isn't installed and CARAVAN_NO_PERL_DOWNLOAD is set/, "and says why";
    unlike $app->stderr, qr/installing it/, "without trying a download";
}

done_testing;
