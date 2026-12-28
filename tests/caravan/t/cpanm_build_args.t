# caravan: a cpanfile's configure_args go to the dist's Makefile.PL. From cpanminus's
# xt/build_args.t (`cpanm --configure-args`).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

# DBD::mysql needs DBI to configure, and DBI 1.656+ requires perl 5.12
plan skip_all => "DBI requires perl 5.12" if $] < 5.012;

my $app = cli(own_home => 1);
$app->write_cpanfile("requires 'DBD::mysql', configure_args => '--help';\n");
$app->run("install");
isnt $app->exit_code, 0, "Makefile.PL --help prints its help and makes no Makefile";
like $app->stderr, qr/Configuring DBD-mysql-\S+ failed/;
my $log = $app->build_log;
like $log, qr/^Building with the cpanfile's options: \{"configure_args":"--help"/m, "the cpanfile's options" or diag $log;
like $app->stderr, qr/^  \| \$ \S*perl\S* Makefile\.PL --help$/m, "Makefile.PL got the args";
like $log, qr/Print this message/, "and printed its help";
like $log, qr/Configure failed for DBD-mysql-/;

done_testing;
