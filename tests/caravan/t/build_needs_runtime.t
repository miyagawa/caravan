# caravan: builds into the artifact repository run make while their runtime requirements install (PER-53). A dist
# whose make loads a module it declares only as a runtime requirement builds again once
# they are done, instead of failing. (Digest::SHA3: an XS build, and not installed in a usual
# perl, whose site_perl make would otherwise find it in.)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();

my $app = cli(clean => 1);
$app->dir->child("Late-Use-0.01/lib/Late")->mkpath;
$app->write_file("Late-Use-0.01/lib/Late/Use.pm", "package Late::Use;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Late-Use-0.01/Makefile.PL", <<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Late::Use', VERSION => '0.01', PREREQ_PM => { 'Digest::SHA3' => 0 });
sub MY::postamble { "pure_all :: loads_sha3\n\nloads_sha3 :\n\t\$(FULLPERL) -MDigest::SHA3 -e 1\n" }
PL
$app->cmd($^X, "-e", q{alarm shift; exec @ARGV or die $!}, "300", $caravan, "cpm", "install", "-L", "lib", "./Late-Use-0.01");
is $app->exit_code, 0, "builds although make needs a runtime requirement" or diag $app->stderr;
$app->cmd_ok("perl", "-Ilib/lib/perl5", "-MLate::Use", "-MDigest::SHA3", "-e", "1");

# a build that fails with its runtime requirements there too fails the install: it's tried twice,
# not again and again. (An artifact repository of its own: Digest::SHA3 is still to install.)
$app = cli(clean => 1);
$app->dir->child("Late-Broken-0.01/lib/Late")->mkpath;
$app->write_file("Late-Broken-0.01/lib/Late/Broken.pm", "package Late::Broken;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Late-Broken-0.01/Makefile.PL", <<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Late::Broken', VERSION => '0.01', PREREQ_PM => { 'Digest::SHA3' => 0 });
sub MY::postamble { "pure_all :: broken\n\nbroken :\n\t\$(FULLPERL) -e 'exit 1'\n" }
PL
{
    my $logs = $app->dir->child("logs");
    local $ENV{CARAVAN_LOG_DIR} = "$logs";
    $app->cmd($^X, "-e", q{alarm shift; exec @ARGV or die $!}, "300", $caravan, "cpm", "install", "-w", "2", "-L", "lib2", "./Late-Broken-0.01");
    isnt $app->exit_code, 0, "a build that fails both times fails the install";
    isnt $app->exit_code, 142, "and ends";
    my $log = join "", map { Path::Tiny::path($_)->slurp } glob "$logs/*/*.log";
    is((() = $log =~ /-> building again with the runtime requirements/g), 1, "it was built again once") or diag $log;
}

done_testing;
