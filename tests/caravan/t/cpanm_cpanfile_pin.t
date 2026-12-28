# caravan: a cpanfile's `== VERSION` pins install that release, a core module's too. From
# cpanminus's xt/cpanfile_pin.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use Caravan::Test::Snapshot;

my $app = cli();
my $dists = sub { map { $_->name => $_ } Caravan::Test::Snapshot->load($app->dir->child("$_[0]/cpanfile.snapshot"))->distributions };

{
    my $d = testdist($app, "cpanfile_pin");
    $app->run_in_dir($d, "install");
    is $app->exit_code, 0 or diag $app->stderr;
    my %d = $dists->("cpanfile_pin");
    is $d{"Path-Class-0.26"} && $d{"Path-Class-0.26"}->pathname, "K/KW/KWILLIAMS/Path-Class-0.26.tar.gz", "== 0.26";
    is $d{"Data-Dumper-2.139"} && $d{"Data-Dumper-2.139"}->pathname, "S/SM/SMUELLER/Data-Dumper-2.139.tar.gz", "== 2.139 of a core module";
    ok $d{"Module-Refresh-0.17"}, "== 0.17";
    ok $d{"Test-Differences-0.61"}, "== 0.61";
    $app->run_in_dir($d, "exec", "perl", "-MPath::Class", "-MData::Dumper", "-e", 'print "$Path::Class::VERSION $Data::Dumper::VERSION"');
    is $app->stdout, "0.26 2.139", "the pinned releases are on \@INC" or diag $app->stderr;
}

{
    # Carp 1.35 is a minimum; Exporter == 5.70 an exact release of a core module
    my $d = testdist($app, "cpanfile_pin_core");
    $app->run_in_dir($d, "install");
    is $app->exit_code, 0, "core modules pinned" or diag $app->stderr;
    my %d = $dists->("cpanfile_pin_core");
    is $d{"Exporter-5.70"} && $d{"Exporter-5.70"}->pathname, "T/TO/TODDR/Exporter-5.70.tar.gz", "Exporter == 5.70";
    $app->run_in_dir($d, "exec", "perl", "-MExporter", "-e", 'print $Exporter::VERSION');
    is $app->stdout, "5.70";
}

done_testing;
