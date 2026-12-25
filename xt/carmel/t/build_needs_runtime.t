# bead: builds into the artifact repository run make while their runtime requirements install (PER-53). A dist
# whose make loads a module it declares only as a runtime requirement builds again once
# they are done, instead of failing. (Digest::SHA3: an XS build, and not installed in a usual
# perl, whose site_perl make would otherwise find it in.)
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();

my $app = cli(clean => 1);
$app->dir->child("Late-Use-0.01/lib/Late")->mkpath;
$app->write_file("Late-Use-0.01/lib/Late/Use.pm", "package Late::Use;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Late-Use-0.01/Makefile.PL", <<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Late::Use', VERSION => '0.01', PREREQ_PM => { 'Digest::SHA3' => 0 });
sub MY::postamble { "pure_all :: loads_sha3\n\nloads_sha3 :\n\t\$(FULLPERL) -MDigest::SHA3 -e 1\n" }
PL
$app->cmd($^X, "-e", q{alarm shift; exec @ARGV or die $!}, "300", $bead, "cpm", "install", "-L", "lib", "./Late-Use-0.01");
is $app->exit_code, 0, "builds although make needs a runtime requirement" or diag $app->stderr;
$app->cmd_ok("perl", "-Ilib/lib/perl5", "-MLate::Use", "-MDigest::SHA3", "-e", "1");

done_testing;
